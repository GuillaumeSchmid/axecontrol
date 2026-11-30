--!strict
-- Axe-Edit's shortcuts: the arrows move the grid selection, Ctrl+3 selects scene 3.
-- Space (bypass) is not checked here: the fake unit answers the re-read that follows a bypass
-- write with its fixture, so the toggle cannot be observed. It is unit-tested in state.rs.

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
local function selected(): any return widget("status.selected"):state().value end

eventually(function() return try_widget("grid.cell.1.5") ~= nil end)
widget("grid.cell.1.5"):click() -- the amp
eventually(function() return selected() == "selected eid 58" end)
root():key("ArrowRight") -- the cab is next in the chain
eventually(function() return selected() == "selected eid 62" end)
root():key("ArrowLeft")
eventually(function() return selected() == "selected eid 58" end)
root():key("command-3")
eventually(function() return widget("scene.2"):state().selected == true end)
