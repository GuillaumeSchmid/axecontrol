--!strict
-- Clicking the amp cell opens its param panel.
wait_until(function() return try_widget("grid.cell.1.5") ~= nil end, { timeout_ms = 10000 })
local amp = widget("grid.cell.1.5")
amp:click()
wait_until(function()
    return #root():widget_list({ id_prefix = "block.param." }) > 0
end, { timeout_ms = 5000 })
assert_widget_exists("block.bypass")
