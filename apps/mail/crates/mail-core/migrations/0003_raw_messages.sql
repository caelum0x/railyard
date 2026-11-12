-- Messages submitted as finished RFC 5322 bytes (SMTP submission, Supabase
-- hook relays). The worker DKIM-signs and sends them as-is instead of
-- rebuilding MIME from the structured columns.
ALTER TABLE mail_emails ADD COLUMN IF NOT EXISTS raw_message BYTEA;
