use super::{Preview, element_icon};

pub(super) fn auto_body(template: &str) -> Option<&str> {
    let mut body = template.strip_prefix("@#auto_tooltip#@")?.trim();
    while body.get(..4).is_some_and(|prefix| prefix.eq_ignore_ascii_case("<br>")) {
        body = body[4..].trim();
    }
    Some(body)
}

pub(super) fn replace_tokens(template: &str, value: &impl Fn(&str) -> Option<String>) -> String {
    let mut rest = template;
    let mut text = String::with_capacity(rest.len());
    while let Some((before, after)) = rest.split_once("#@") {
        text.push_str(before);
        let len = after.bytes().take_while(|&ch| ch.is_ascii_alphanumeric() || ch == b'_').count();
        let token = &after[..len];
        if let Some(tail) = after[len..].strip_prefix("@#").or_else(|| after[len..].strip_prefix("#@")) {
            if let Some(replacement) = value(token) {
                text.push_str(&replacement);
            }
            rest = tail;
        } else {
            text.push_str("#@");
            rest = after;
        }
    }
    text.push_str(rest);
    text
}

pub(super) fn element_token(name: &str) -> Option<&'static str> {
    Some(element_icon(match name {
        "NOMAL" | "NORMAL" => 0,
        "FIRE" => 1,
        "WATER" => 2,
        "WIND" => 3,
        "EARTH" => 4,
        "LIGHT" => 5,
        "DARK" => 6,
        _ => return None,
    }))
}

pub(super) fn element_token_owned(name: &str) -> Option<String> {
    element_token(name).map(str::to_owned)
}

pub(super) fn resolve_inline_strings<'a>(
    text: &str,
    lookup: &impl Fn(i32) -> Option<&'a str>,
    on_missing: &impl Fn(i32),
) -> String {
    fn expand<'a>(
        text: &str,
        lookup: &impl Fn(i32) -> Option<&'a str>,
        on_missing: &impl Fn(i32),
        depth: usize,
    ) -> String {
        let mut rendered = String::with_capacity(text.len());
        let mut rest = text;
        while let Some((before, after)) = rest.split_once("<$") {
            rendered.push_str(before);
            let Some((raw, tail)) = after.split_once('>') else {
                rendered.push_str("<$");
                return rendered + after;
            };
            if let Some((key, fallback)) = raw.split_once(':')
                && let Ok(id) = key.parse::<i32>()
            {
                if let Some(replacement) = (depth < 8).then(|| lookup(id)).flatten() {
                    rendered.push_str(&expand(replacement, lookup, on_missing, depth + 1));
                } else {
                    on_missing(id);
                    rendered.push_str(fallback);
                }
            } else {
                rendered.push_str("<$");
                rendered.push_str(raw);
                rendered.push('>');
            }
            rest = tail;
        }
        rendered + rest
    }

    expand(text, lookup, on_missing, 0)
}

pub(super) fn compact_decimal(value: f64, decimals: usize) -> String {
    let number = format!("{value:.decimals$}");
    let compact = if number.contains('.') { number.trim_end_matches('0').trim_end_matches('.') } else { &number };
    if compact == "-0" { "0".to_owned() } else { compact.to_owned() }
}

pub(super) fn game_time(preview: &Preview<'_, '_>, mut seconds: f32) -> String {
    if !seconds.is_finite() || seconds == 0.0 {
        return String::new();
    }
    let negative = seconds < 0.0;
    seconds = seconds.abs();
    let mut parts = Vec::new();
    for (seconds_per_unit, label, fallback) in
        [(86400.0, 7026, "day(s)"), (3600.0, 7023, "hour(s)"), (60.0, 7024, "min")]
    {
        if seconds >= seconds_per_unit {
            let total = (seconds / seconds_per_unit).trunc();
            parts.push(format!("{total:.0}{}", preview.string(label, fallback)));
            seconds -= total * seconds_per_unit;
        }
    }
    if seconds != 0.0 {
        let decimals = usize::from(seconds.fract() != 0.0);
        parts.push(format!("{seconds:.decimals$}{}", preview.string(7025, "sec")));
    }
    let sign = if negative && seconds != 0.0 { "-" } else { "" };
    format!("{sign}{}", parts.join(" "))
}

#[derive(Clone, Copy)]
enum MarkupToken<'a> {
    Text(&'a str),
    Break(&'a str),
    Size(i32, &'a str),
    VisibleTag(&'a str),
    Tag(&'a str),
}

impl<'a> MarkupToken<'a> {
    fn text(self) -> &'a str {
        match self {
            Self::Text(s) | Self::Break(s) | Self::Size(_, s) | Self::VisibleTag(s) | Self::Tag(s) => s,
        }
    }

    fn visible(self) -> bool {
        matches!(self, Self::VisibleTag(_)) || matches!(self, Self::Text(text) if !text.trim().is_empty())
    }
}

fn markup_tokens(mut rest: &str) -> impl Iterator<Item = MarkupToken<'_>> {
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        if rest.starts_with('<')
            && let Some(end) = rest.find('>')
        {
            let (tag, tail) = rest.split_at(end + 1);
            rest = tail;
            let body = &tag[1..end];
            if body.eq_ignore_ascii_case("br") || body.eq_ignore_ascii_case("br/") {
                return Some(MarkupToken::Break(tag));
            }
            if body
                .get(..5)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("size:") || prefix.eq_ignore_ascii_case("size="))
                && let Ok(size) = body[5..].parse::<i32>()
            {
                return Some(MarkupToken::Size(size, tag));
            }
            if body.starts_with('$') || body.starts_with("icon:") {
                return Some(MarkupToken::VisibleTag(tag));
            }
            return Some(MarkupToken::Tag(tag));
        }
        let first = rest.chars().next()?.len_utf8();
        let end = rest[first..].find('<').map_or(rest.len(), |i| i + first);
        let (text, tail) = rest.split_at(end);
        rest = tail;
        Some(MarkupToken::Text(text))
    })
}

pub(super) fn plain_name(markup: &str) -> String {
    markup_tokens(markup)
        .filter_map(|token| match token {
            MarkupToken::Text(text) => Some(text),
            _ => None,
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

/// SFrame keeps formatting across breaks and collapses runs to a 4 px spacer.
pub(super) fn collapse_breaks(markup: &str) -> String {
    let tokens: Vec<_> = markup_tokens(markup).collect();
    let mut result = String::with_capacity(markup.len());
    let mut size = 10;
    let mut start = 0;
    let mut seen_visible = false;
    let mut flush = |run: &[MarkupToken<'_>], edge: bool, out: &mut String| {
        let mut breaks = 0;
        for token in run {
            match token {
                MarkupToken::Break(_) => breaks += 1,
                MarkupToken::Size(next, _) => size = *next,
                _ => {}
            }
        }
        if edge {
            for token in run.iter().filter(|token| matches!(token, MarkupToken::Size(_, _) | MarkupToken::Tag(_))) {
                out.push_str(token.text());
            }
        } else if breaks <= 1 {
            for token in run {
                out.push_str(token.text());
            }
        } else {
            out.push_str("<BR>");
            for token in run.iter().filter(|token| matches!(token, MarkupToken::Tag(_))) {
                out.push_str(token.text());
            }
            out.push_str(&format!("<size:4><BR><size:{size}>"));
        }
    };
    for (index, token) in tokens.iter().enumerate() {
        if token.visible() {
            flush(&tokens[start..index], !seen_visible, &mut result);
            seen_visible = true;
            result.push_str(token.text());
            start = index + 1;
        }
    }
    flush(&tokens[start..], true, &mut result);
    result
}
