-- YSM Summon Editor change script for MariaDB
-- Generated: 2026-11-18 22:28:07
-- Run as a standalone transaction in the target database.
DELIMITER //
BEGIN NOT ATOMIC
DECLARE new_tree_id INT;
DECLARE new_stat_id INT;
DECLARE EXIT HANDLER FOR SQLEXCEPTION BEGIN ROLLBACK; RESIGNAL; END;
SET TRANSACTION ISOLATION LEVEL SERIALIZABLE;
START TRANSACTION;
UPDATE StatResource SET `str` = 164, `vit` = 224, `dex` = 78, `agi` = 58, `int` = 66, `men` = 76, `luk` = 39 WHERE id = 31217;
COMMIT;
END//
DELIMITER ;
