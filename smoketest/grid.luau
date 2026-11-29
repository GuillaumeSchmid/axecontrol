--!strict
-- Fake mode: the preset's blocks render as grid cells (only occupied cells have ids),
-- spanning the grid, and the amp cell (row 1, col 5) is present.
wait_until(function() return try_widget("grid.cell.1.5") ~= nil end, { timeout_ms = 10000 })
local cells = root():widget_list({ id_prefix = "grid.cell." })
assert(#cells >= 10, "expected the fixture's blocks, got " .. #cells)
assert(try_widget("grid.cell.1.11") ~= nil, "rightmost chain cell missing")
assert(try_widget("grid.cell.1.14") == nil, "cell beyond the 14 columns")
