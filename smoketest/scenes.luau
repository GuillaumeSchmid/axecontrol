--!strict
-- Clicking scene.3 makes it the selected scene in the UI (frames are not observable here).
wait_until(function() return try_widget("grid.cell.1.5") ~= nil end, { timeout_ms = 10000 })
widget("scene.3"):click()
wait_until(function()
    return widget("scene.3"):state().selected == true
end, { timeout_ms = 5000 })
