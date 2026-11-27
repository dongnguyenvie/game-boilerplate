-- Indexes behind the member directory and the admin member search (users; ACC-191, ENG-600).
-- Never edit this file once it is applied (ENG-400): a later change is a new migration.

-- ACC-191: `members` pages active members by (created_at DESC, id DESC) on a keyset cursor.
CREATE INDEX users_directory_idx ON users (created_at DESC, id DESC) WHERE status = 'ACTIVE';

-- The name searches: `first_name ILIKE '%q%'` (members) and `ILIKE 'q%'` (admin `adminUsers`).
-- pg_trgm is a trusted extension (Postgres 13+): the database owner can create it.
CREATE EXTENSION IF NOT EXISTS pg_trgm;
CREATE INDEX users_first_name_trgm_idx ON users USING gin (first_name gin_trgm_ops);
