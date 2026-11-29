--!strict
-- Escape in the preset-name field discards the edit. Each step must prove itself.
-- (egui itself reverts the TextEdit buffer on Escape, so this checks the visible behaviour.)
local ORIG = "Devs Gift Of Tone"

-- An idle app can miss a capture window; retry the wait instead of failing on that.
local function eventually(pred: () -> boolean)
    local err: any = nil
    for _ = 1, 6 do
        local ok, e = pcall(function() wait_until(pred, { timeout_ms = 3000 }) end)
        if ok then return end
        err = e
        pcall(function() root():raw_pointer_move({ x = 400, y = 300 }) end) -- wake an idle loop
    end
    error(err)
end
local function value(): any return widget("topbar.preset_name"):state().value end

root():focus()
eventually(function() return try_widget("grid.cell.1.5") ~= nil end)
eventually(function() return value() == ORIG end)
widget("topbar.preset_name"):focus()
eventually(function() return widget("topbar.preset_name"):state().focused == true end)
widget("topbar.preset_name"):type_text("XYZ")
eventually(function() return value() == ORIG .. "XYZ" end)
root():key("Escape")
eventually(function() return value() == ORIG end)
