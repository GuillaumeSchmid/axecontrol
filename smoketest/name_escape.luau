--!strict
-- Escape in the preset-name field restores the original name.
wait_until(function() return try_widget("grid.cell.1.5") ~= nil end, { timeout_ms = 10000 })
local name = widget("topbar.preset_name")
assert(name:state().value == "Devs Gift Of Tone", "unexpected initial name")
name:focus()
name:type_text("XYZ")
root():key("Escape")
wait_until(function()
    return widget("topbar.preset_name"):state().value == "Devs Gift Of Tone"
end, { timeout_ms = 3000 })
