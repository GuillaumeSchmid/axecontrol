--!strict
-- Escape in the preset-name field discards the edit. Each step must prove itself.
local ORIG = "Devs Gift Of Tone"
wait_until(function() return try_widget("grid.cell.1.5") ~= nil end, { timeout_ms = 10000 })
local name = widget("topbar.preset_name")
wait_until(function() return widget("topbar.preset_name"):state().value == ORIG end, { timeout_ms = 5000 })
name:focus()
wait_until(function() return widget("topbar.preset_name"):state().focused == true end, { timeout_ms = 3000 })
name:type_text("XYZ")
wait_until(function() return widget("topbar.preset_name"):state().value == ORIG .. "XYZ" end, { timeout_ms = 3000 })
root():key("Escape")
wait_until(function() return widget("topbar.preset_name"):state().value == ORIG end, { timeout_ms = 3000 })
