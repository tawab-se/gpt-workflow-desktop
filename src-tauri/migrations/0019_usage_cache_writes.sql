-- Cache writes are billed at a premium over the base input rate, while cache
-- reads are billed at a discount, so the two cannot share one column: folding
-- them together made a write look like a read and under-reported every cached
-- call. Existing rows predate prompt caching on the Anthropic transport and
-- are correct at the default of zero.
ALTER TABLE usage_events ADD COLUMN cache_write_tokens INTEGER NOT NULL DEFAULT 0;
