ALTER TABLE messages ADD COLUMN delivery_status TEXT NOT NULL DEFAULT 'completed'
  CHECK (delivery_status IN ('streaming','completed','failed','cancelled'));
