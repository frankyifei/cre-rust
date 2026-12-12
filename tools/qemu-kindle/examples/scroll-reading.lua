-- Exercise continuous reading: switch to scroll view, page forward/backward
-- through KOReader's GotoViewRel path, then switch back to page view.

local logger = require("logger")
local Event = require("ui/event")

return function(ui)
    local doc = ui.document
    logger.info("scroll-reading: start", ui.view.view_mode,
        doc:getCurrentPage(), doc:getCurrentPos())

    ui:handleEvent(Event:new("SetViewMode", "scroll"))
    logger.info("scroll-reading: scroll", doc:getCurrentPage(),
        doc:getCurrentPos(), "visible", doc:getVisiblePageCount())

    for step = 1, 6 do
        ui:handleEvent(Event:new("GotoViewRel", 1))
        logger.info("scroll-reading: down", step,
            doc:getCurrentPage(), doc:getCurrentPos())
    end
    for step = 1, 3 do
        ui:handleEvent(Event:new("GotoViewRel", -1))
        logger.info("scroll-reading: up", step,
            doc:getCurrentPage(), doc:getCurrentPos())
    end

    local selection = doc:getTextFromPositions({ x = 120, y = 200 }, { x = 400, y = 600 })
    logger.info("scroll-reading: selection", selection and #selection.text or -1,
        selection and selection.pos0 and doc:getPageFromXPointer(selection.pos0) or -1,
        selection and selection.pos1 and doc:getPageFromXPointer(selection.pos1) or -1)

    ui:handleEvent(Event:new("SetViewMode", "page"))
    logger.info("scroll-reading: page", doc:getCurrentPage(),
        doc:getCurrentPos(), "visible", doc:getVisiblePageCount())
end
