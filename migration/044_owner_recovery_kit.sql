-- Kit de recuperação do proprietário (tela de portão, aprovado em 27/12/2026).
-- Migration aditiva e forward-only: nenhuma tabela existente é alterada.
--
-- Guarda SOMENTE:
--   * o hash Argon2id da chave de recuperação (a chave em si nunca é
--     persistida; ela é mostrada uma única vez no primeiro acesso, na
--     recuperação e na regeneração);
--   * uma segunda cópia cifrada da chave do cofre (AES-256-GCM com chave
--     derivada por Argon2id da chave de recuperação), no mesmo formato da
--     cópia derivada da senha em owner_key_recovery (migration 008).
--
-- O SQLite continua NÃO criptografado nesta fase: a senha e a chave de
-- recuperação são travas do aplicativo e protegem a chave do cofre, não o
-- arquivo do banco. Contas criadas antes desta migration simplesmente não
-- têm linha aqui até gerarem o kit em Ajustes (ou recuperarem o acesso).
-- Os contadores de tentativas dão rate-limit próprio à recuperação, sem
-- compartilhar o bloqueio da senha.
CREATE TABLE IF NOT EXISTS owner_recovery_kit (
  installation_id TEXT PRIMARY KEY NOT NULL REFERENCES owner_accounts(installation_id) ON DELETE CASCADE,
  recovery_key_hash TEXT NOT NULL,
  salt BLOB NOT NULL CHECK(length(salt) = 16),
  nonce BLOB NOT NULL CHECK(length(nonce) = 12),
  ciphertext BLOB NOT NULL CHECK(length(ciphertext) = 48),
  failed_attempts INTEGER NOT NULL DEFAULT 0 CHECK (failed_attempts >= 0),
  locked_until INTEGER NOT NULL DEFAULT 0 CHECK (locked_until >= 0),
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);
