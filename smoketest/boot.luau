--!strict
-- App boots and the connection status widget exists.
wait_until(function() return try_widget("status.connection") ~= nil end, { timeout_ms = 10000 })
local w = widget("status.connection")
assert(w.id == "status.connection", "status.connection missing")
