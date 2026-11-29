CREATE TABLE mail_rules (
 account TEXT NOT NULL, id TEXT NOT NULL, priority INTEGER NOT NULL,
 enabled INTEGER NOT NULL, definition TEXT NOT NULL,
 PRIMARY KEY(account,id)
) WITHOUT ROWID;
CREATE INDEX mail_rules_order ON mail_rules(account,priority,id);
CREATE TABLE mail_rule_previews (
 account TEXT NOT NULL, id TEXT NOT NULL, folder TEXT NOT NULL, epoch INTEGER NOT NULL,
 rules TEXT NOT NULL, hits TEXT NOT NULL, created INTEGER NOT NULL DEFAULT(unixepoch()),
 PRIMARY KEY(account,id)
) WITHOUT ROWID;
CREATE TABLE mail_rule_runs (
 id INTEGER PRIMARY KEY, account TEXT NOT NULL, rule_id TEXT NOT NULL, rule_name TEXT NOT NULL,
 local_id TEXT NOT NULL, folder TEXT NOT NULL, epoch INTEGER NOT NULL, uid INTEGER NOT NULL,
 subject TEXT NOT NULL, kind TEXT NOT NULL, target TEXT NOT NULL, trigger TEXT NOT NULL,
 action_id INTEGER, detail TEXT NOT NULL DEFAULT '', created INTEGER NOT NULL DEFAULT(unixepoch())
);
CREATE UNIQUE INDEX mail_rule_effects ON mail_rule_runs(account,rule_id,local_id,kind,target) WHERE action_id IS NOT NULL;
CREATE UNIQUE INDEX mail_rule_skips ON mail_rule_runs(account,rule_id,local_id,kind,target,folder,epoch,uid) WHERE action_id IS NULL;
CREATE INDEX mail_rule_runs_queue ON mail_rule_runs(account,action_id);
