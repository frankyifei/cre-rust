-- Drive KOReader's corner-drag selection through a real CreDocument.
--
-- Run with the native emulator or the qemu harness:
--   QK_SCRIPT=<this file> kodev run -b <book>
--
-- The script picks a real word near the top of the page as the selection
-- anchor, then repeats the bottom-right corner pan several times. Each one
-- should scroll the viewport and grow the selection across pages.

local logger = require("logger")
local Geom = require("ui/geometry")

local function selection_pages(doc, selection)
    if not selection or not selection.pos0 then
        return -1, -1, -1
    end
    return #selection.text,
        doc:getPageFromXPointer(selection.pos0),
        doc:getPageFromXPointer(selection.pos1)
end

return function(ui)
    local doc = ui.document
    local highlight = ui.highlight

    local anchor_y
    for y = 60, math.floor(ui.dimen.h * 0.4), 8 do
        local word = doc:getWordFromPosition({ x = 100, y = y })
        if word then
            anchor_y = y
            break
        end
    end
    logger.info("scroll-selection: anchor", anchor_y)

    highlight.restore_page_mode_func = nil
    highlight.hold_pos = ui.view:screenToPageTransform(Geom:new{
        x = 100, y = anchor_y, w = 0, h = 0,
    })
    highlight.selected_text_start_xpointer = doc:getXPointer()
    highlight.allow_corner_scroll = true
    highlight.allow_hold_pan_corner_scroll = true
    highlight.was_in_some_corner = nil

    local corner = Geom:new{
        x = math.floor(ui.dimen.w * 0.95),
        y = math.floor(ui.dimen.h * 0.95), w = 0, h = 0,
    }
    local middle = Geom:new{
        x = 200, y = math.floor(ui.dimen.h * 0.8), w = 0, h = 0,
    }

    logger.info("scroll-selection: start", doc:getCurrentPage(), doc:getCurrentPos())
    for step = 1, 5 do
        local ok, err = pcall(function() highlight:onHoldPan(nil, { pos = corner }) end)
        logger.info("scroll-selection: corner", step, ok, err,
            "page", doc:getCurrentPage(), "pos", doc:getCurrentPos(),
            "anchor_y", highlight.hold_pos.y)
        local pan_ok, pan_err = pcall(function()
            highlight:onHoldPan(nil, { pos = middle })
        end)
        local chars, page0, page1 = selection_pages(doc, highlight.selected_text)
        logger.info("scroll-selection: extend", step, pan_ok, pan_err,
            "chars", chars, "pages", page0, page1)
    end
end
