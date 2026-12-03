-- Add up migration script here
DROP INDEX idx_orders_customer_id;
CREATE INDEX idx_orders_customer_cursor ON orders (customer_id, created_at DESC, id DESC);