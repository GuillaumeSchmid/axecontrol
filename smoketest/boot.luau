--!strict
-- App boots and the fake unit connects.
wait_until(function()
    local w = try_widget("status.connection")
    return w ~= nil and w:state().value == "Connected"
end, { timeout_ms = 10000 })
