--!strict
-- The preset browser lists the fake unit's directory, filters it, and a row click switches.
wait_until(function() return try_widget("grid.cell.1.5") ~= nil end, { timeout_ms = 10000 })
widget("topbar.presets"):click()
wait_until(function() return try_widget("presets.row.0") ~= nil end, { timeout_ms = 10000 })
assert_widget_exists("presets.row.1")
assert_widget_exists("presets.refresh")
widget("presets.search"):focus()
widget("presets.search"):type_text("still")
wait_until(function()
    return try_widget("presets.row.2") ~= nil and try_widget("presets.row.0") == nil
end, { timeout_ms = 5000 })
widget("presets.row.2"):click()
-- The switch clears the decoded blocks until the re-read; the fake unit stays on preset 0.
wait_until(function() return try_widget("grid.cell.1.5") ~= nil end, { timeout_ms = 10000 })
