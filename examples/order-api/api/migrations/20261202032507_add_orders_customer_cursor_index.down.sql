-- Add down migration script here
DROP INDEX idx_orders_customer_cursor;
CREATE INDEX idx_orders_customer_id ON orders (customer_id);