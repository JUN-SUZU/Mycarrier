CREATE TABLE IF NOT EXISTS revision (
    singleton boolean PRIMARY KEY DEFAULT true CHECK(singleton),
    version bigint NOT NULL DEFAULT 1
);
INSERT INTO revision DEFAULT VALUES ON CONFLICT DO NOTHING;

CREATE TABLE IF NOT EXISTS accounts (
    id uuid PRIMARY KEY,
    email text NOT NULL UNIQUE CHECK(email=lower(email)),
    password text NOT NULL CHECK(password LIKE '{ARGON2ID}$argon2id$%')
);
CREATE TABLE IF NOT EXISTS domains (
    id uuid PRIMARY KEY,
    name text NOT NULL UNIQUE CHECK(name=lower(name)),
    dns jsonb NOT NULL
);
CREATE TABLE IF NOT EXISTS rules (
    id uuid PRIMARY KEY,
    domain_id uuid NOT NULL REFERENCES domains(id) ON DELETE RESTRICT,
    kind text NOT NULL CHECK(kind IN ('exact','regex')),
    pattern text NOT NULL,
    priority bigint NOT NULL UNIQUE DEFERRABLE INITIALLY DEFERRED,
    UNIQUE(domain_id,kind,pattern)
);
CREATE TABLE IF NOT EXISTS targets (
    rule_id uuid NOT NULL REFERENCES rules(id) ON DELETE CASCADE,
    account_id uuid NOT NULL REFERENCES accounts(id) ON DELETE RESTRICT,
    PRIMARY KEY(rule_id,account_id)
);
CREATE INDEX IF NOT EXISTS targets_account ON targets(account_id);
CREATE TABLE IF NOT EXISTS trash (
    id uuid PRIMARY KEY,
    email text NOT NULL,
    deleted_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX IF NOT EXISTS trash_age ON trash(deleted_at);
-- A committed intent survives a failed account transaction. No passwords here.
CREATE TABLE IF NOT EXISTS movement (
    singleton boolean PRIMARY KEY DEFAULT true CHECK(singleton),
    source uuid,
    destination uuid NOT NULL,
    kind text NOT NULL CHECK(kind IN ('create','delete','restore'))
);
CREATE OR REPLACE VIEW mail_users AS
SELECT email, password, id::text || '@mailbox.invalid' AS address,
       id::text AS mailbox FROM accounts;
CREATE TABLE IF NOT EXISTS server (
    singleton boolean PRIMARY KEY DEFAULT true CHECK(singleton),
    hostname text NOT NULL,
    ips jsonb NOT NULL
);
-- Do not include secret material in domains, mail_users or any snapshot.
CREATE TABLE IF NOT EXISTS dkim_keys (
    domain_id uuid PRIMARY KEY REFERENCES domains(id) ON DELETE CASCADE,
    private_pem bytea NOT NULL
);
REVOKE ALL ON dkim_keys FROM PUBLIC;
