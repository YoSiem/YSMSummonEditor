use super::{Backend, Fault, Server, envelope, valid_id};
use crate::output;
use serde_json::Value;
use std::collections::HashMap;
use std::io::{self, BufRead};
use std::sync::{Arc, Mutex, mpsc};

type Pending = Arc<Mutex<HashMap<String, bool>>>;

// Read cancellation independently of the serial database executor. Already-started transactions
// finish atomically; cancelled calls produce no response and queued ones never start.
pub(crate) fn serve(backend: Backend) -> Result<(), String> {
    let (send, receive) = mpsc::sync_channel::<Value>(64);
    let pending: Pending = Default::default();
    let cancellations = pending.clone();
    let worker = std::thread::Builder::new()
        .name("ysm-mcp".into())
        .spawn(move || -> Result<(), String> {
            let mut server = Server::new(backend);
            for msg in receive {
                let key = msg.get("id").filter(|i| valid_id(i)).map(Value::to_string);
                if let Some(k) = &key {
                    let mut map = cancellations.lock().map_err(|_| "Request state unavailable.")?;
                    if map.get(k) == Some(&true) {
                        map.remove(k);
                        continue;
                    }
                }
                let reply = server.handle(&msg);
                let mut map = cancellations.lock().map_err(|_| "Request state unavailable.")?;
                let cancelled = key.is_some_and(|k| map.remove(&k) == Some(true));
                if !cancelled && let Some(reply) = reply {
                    output(io::stdout().lock(), &reply).map_err(|e| e.to_string())?;
                }
            }
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    let mut input = io::stdin().lock();
    let mut line = Vec::new();
    loop {
        line.clear();
        if input.read_until(b'\n', &mut line).map_err(|e| e.to_string())? == 0 {
            break;
        }
        let msg: Value = match serde_json::from_slice(&line) {
            Ok(value) => value,
            Err(_) => {
                output(io::stdout().lock(), &Fault::new(-32700, "Parse error").reply(Value::Null))
                    .map_err(|e| e.to_string())?;
                continue;
            }
        };
        if let Ok((method, id, params)) = envelope(&msg) {
            let mut map = pending.lock().map_err(|_| "Request state unavailable.")?;
            if method == "notifications/cancelled" && id.is_none() {
                if let Some(cancelled) = map.get_mut(&params["requestId"].to_string()) {
                    *cancelled = true;
                }
                continue;
            }
            // initialize itself is not cancellable.
            if method != "initialize"
                && let Some(id) = id
            {
                let key = id.to_string();
                if map.contains_key(&key) {
                    output(
                        io::stdout().lock(),
                        &Fault::new(-32600, "Duplicate in-flight request ID").reply(id.clone()),
                    )
                    .map_err(|e| e.to_string())?;
                    continue;
                }
                map.insert(key, false);
            }
        }
        send.send(msg).map_err(|_| "MCP executor stopped.")?;
    }
    drop(send);
    worker.join().map_err(|_| "MCP executor stopped.".to_owned())?
}
