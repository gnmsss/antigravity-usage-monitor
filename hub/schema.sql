-- Antigravity Usage Monitor Group Hub — Shared SQLite / Cloudflare D1 Schema (v1)
-- Compatible with BOTH Cloudflare D1 and Node.js 22+ built-in node:sqlite (WAL mode).
-- Stores ONLY numeric usage buckets, model pool enums, quota percentages, and anonymous hashes.
-- NEVER stores conversation text, prompts, titles, workspace paths, or Google credentials.

CREATE TABLE IF NOT EXISTS groups (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  mode TEXT NOT NULL CHECK (mode IN ('shared_pool', 'independent_pool')),
  webhook_url TEXT NOT NULL DEFAULT '',
  over_quota_policy TEXT NOT NULL DEFAULT 'notify' CHECK (over_quota_policy IN ('notify', 'manual_lock', 'auto_lock')),
  created_at_ms INTEGER NOT NULL,
  updated_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS members (
  id TEXT PRIMARY KEY,
  group_id TEXT NOT NULL REFERENCES groups(id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  bound_email TEXT NOT NULL DEFAULT '',
  token_hash TEXT NOT NULL UNIQUE,
  quota_gemini_pct REAL NOT NULL DEFAULT 20.0,
  quota_third_party_pct REAL NOT NULL DEFAULT 20.0,
  is_admin INTEGER NOT NULL DEFAULT 0,
  locked INTEGER NOT NULL DEFAULT 0,
  lock_reason TEXT NOT NULL DEFAULT '',
  created_at_ms INTEGER NOT NULL,
  updated_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_members_group ON members(group_id);
CREATE INDEX IF NOT EXISTS idx_members_token_hash ON members(token_hash);

-- High-watermark daily buckets per (member, device, day, pool).
-- Monotonic MAX protection guarantees local log deletion can never reduce recorded usage.
CREATE TABLE IF NOT EXISTS usage_buckets (
  member_id TEXT NOT NULL REFERENCES members(id) ON DELETE CASCADE,
  device_id TEXT NOT NULL,
  device_label TEXT NOT NULL DEFAULT '',
  day_key TEXT NOT NULL,
  pool TEXT NOT NULL CHECK (pool IN ('gemini', 'third_party')),
  input_tokens INTEGER NOT NULL DEFAULT 0,
  output_tokens INTEGER NOT NULL DEFAULT 0,
  cache_read_tokens INTEGER NOT NULL DEFAULT 0,
  cache_write_tokens INTEGER NOT NULL DEFAULT 0,
  thinking_tokens INTEGER NOT NULL DEFAULT 0,
  cost_usd REAL NOT NULL DEFAULT 0.0,
  requests INTEGER NOT NULL DEFAULT 0,
  updated_at_ms INTEGER NOT NULL,
  PRIMARY KEY (member_id, device_id, day_key, pool)
);

CREATE INDEX IF NOT EXISTS idx_buckets_member_day ON usage_buckets(member_id, day_key);

-- Latest official quota snapshot reported by each member/device.
CREATE TABLE IF NOT EXISTS device_status (
  member_id TEXT NOT NULL REFERENCES members(id) ON DELETE CASCADE,
  device_id TEXT NOT NULL,
  device_label TEXT NOT NULL DEFAULT '',
  app_version TEXT NOT NULL DEFAULT '',
  account_email TEXT NOT NULL DEFAULT '',
  plan_tier TEXT NOT NULL DEFAULT '',
  has_official_quota INTEGER NOT NULL DEFAULT 0,
  quota_captured_at_ms INTEGER NOT NULL DEFAULT 0,
  gemini_5h_used_pct REAL,
  gemini_5h_reset_at_ms INTEGER,
  gemini_weekly_used_pct REAL,
  gemini_weekly_reset_at_ms INTEGER,
  third_party_5h_used_pct REAL,
  third_party_5h_reset_at_ms INTEGER,
  third_party_weekly_used_pct REAL,
  third_party_weekly_reset_at_ms INTEGER,
  last_sync_at_ms INTEGER NOT NULL,
  PRIMARY KEY (member_id, device_id)
);

CREATE INDEX IF NOT EXISTS idx_device_status_member ON device_status(member_id);

-- Privacy-safe audit trail (high-watermark log-decrease detections, lock events, etc.).
CREATE TABLE IF NOT EXISTS audit_events (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  group_id TEXT NOT NULL REFERENCES groups(id) ON DELETE CASCADE,
  member_id TEXT NOT NULL DEFAULT '',
  device_id TEXT NOT NULL DEFAULT '',
  kind TEXT NOT NULL,
  detail TEXT NOT NULL DEFAULT '',
  created_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_audit_group_time ON audit_events(group_id, created_at_ms DESC);
