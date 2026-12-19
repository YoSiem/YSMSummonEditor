-- YSM Summon Editor change script for MariaDB
-- Generated: 2026-11-18 22:34:04
-- Run as a standalone transaction in the target database.
DELIMITER //
BEGIN NOT ATOMIC
DECLARE new_tree_id INT;
DECLARE new_stat_id INT;
DECLARE EXIT HANDLER FOR SQLEXCEPTION BEGIN ROLLBACK; RESIGNAL; END;
SET TRANSACTION ISOLATION LEVEL SERIALIZABLE;
START TRANSACTION;
DELETE FROM SkillTreeResource WHERE skill_tree_id = 5407;
INSERT INTO SkillTreeResource (skill_tree_id, skill_id, skill_group_id, min_skill_lv, max_skill_lv, lv, job_lv, need_skill_id_1, need_skill_lv_1, need_skill_id_2, need_skill_lv_2, need_skill_id_3, need_skill_lv_3, cenhance_min, cenhance_max, jp_ratio) VALUES (5407, 65136, 0, 1, 5, 110, 1, 0, 0, 0, 0, 0, 0, 0, 0, 1.00);
INSERT INTO SkillTreeResource (skill_tree_id, skill_id, skill_group_id, min_skill_lv, max_skill_lv, lv, job_lv, need_skill_id_1, need_skill_lv_1, need_skill_id_2, need_skill_lv_2, need_skill_id_3, need_skill_lv_3, cenhance_min, cenhance_max, jp_ratio) VALUES (5407, 65137, 0, 1, 5, 130, 1, 0, 0, 0, 0, 0, 0, 0, 0, 1.00);
INSERT INTO SkillTreeResource (skill_tree_id, skill_id, skill_group_id, min_skill_lv, max_skill_lv, lv, job_lv, need_skill_id_1, need_skill_lv_1, need_skill_id_2, need_skill_lv_2, need_skill_id_3, need_skill_lv_3, cenhance_min, cenhance_max, jp_ratio) VALUES (5407, 65138, 0, 1, 5, 150, 1, 0, 0, 0, 0, 0, 0, 0, 0, 1.00);
COMMIT;
END//
DELIMITER ;
