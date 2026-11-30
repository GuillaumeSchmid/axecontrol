--!strict
-- Clicking the amp cell opens its param panel: one tab per editor page, and a page's worth
-- of params instead of the whole block.
wait_until(function() return try_widget("grid.cell.1.5") ~= nil end, { timeout_ms = 10000 })
local amp = widget("grid.cell.1.5")
amp:click()
wait_until(function()
    return #root():widget_list({ id_prefix = "block.param." }) > 0
end, { timeout_ms = 5000 })
assert_widget_exists("block.bypass")
local tabs = root():widget_list({ id_prefix = "block.tab." })
assert(#tabs >= 5, "expected the amp's pages as tabs, got " .. #tabs)
local shown = #root():widget_list({ id_prefix = "block.param." })
assert(shown < 40, "a page should hold a page's worth of params, got " .. shown)
-- Another tab shows other params.
local gain = root():widget_list({ id_prefix = "block.param." })[1].id
widget("block.tab.2"):click()
wait_until(function() return try_widget(gain) == nil end, { timeout_ms = 5000 })
assert(#root():widget_list({ id_prefix = "block.param." }) > 0, "the second page is empty")
