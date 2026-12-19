local Geom = require("ui/geometry")
local UIManager = require("ui/uimanager")
local Event = require("ui/event")
local WidgetContainer = require("ui/widget/container/widgetcontainer")
local logger = require("logger")

local Probe = WidgetContainer:extend{
    name = "creprobe",
    is_doc_only = true,
}

local function env(name, default)
    local value = os.getenv(name)
    if value == nil or value == "" then
        return default
    end
    return value
end

local function parse_pages(value)
    local pages = {}
    for part in tostring(value):gmatch("%d+") do
        pages[#pages + 1] = tonumber(part)
    end
    if #pages == 0 then
        pages = { 1, 2, 3 }
    end
    return pages
end

local function page_list(spec, doc)
    if tostring(spec) == "all" then
        local list = {}
        local count = doc:getPageCount() or 0
        for page = 1, count do
            list[#list + 1] = page
        end
        return list
    end
    return parse_pages(spec)
end

local function write_file(path, text)
    local file = io.open(path, "w")
    if file then
        file:write(text)
        file:close()
        return true
    end
    return false
end

-- Resident, peak and Lua memory of the reader process. `/proc/self/status`
-- exists on the Kindle too, so this reports the same numbers there.
local function memory_text()
    local rss, peak, size = 0, 0, 0
    local file = io.open("/proc/self/status")
    if file then
        for line in file:lines() do
            local key, value = line:match("^(%w+):%s+(%d+) kB")
            if key == "VmRSS" then
                rss = tonumber(value) or rss
            elseif key == "VmHWM" then
                peak = tonumber(value) or peak
            elseif key == "VmSize" then
                size = tonumber(value) or size
            end
        end
        file:close()
    end
    collectgarbage("collect")
    return string.format(
        "rss=%dKiB peak=%dKiB vm=%dKiB lua=%dKiB",
        rss, peak, size, math.floor((collectgarbage("count") or 0))
    )
end

local function free_image(image)
    if type(image) == "function" then
        image(false)
    elseif image and image.free then
        image:free()
    end
end

local function top_widget()
    local top = UIManager:getTopmostVisibleWidget()
    if top then
        return top
    end
    -- Some fullscreen widgets are not returned by getTopmostVisibleWidget in
    -- older KOReader builds; fall back to the raw window stack.
    local stack = UIManager._window_stack
    local entry = stack and stack[#stack]
    return entry and entry.widget or nil
end

function Probe:init()
    local out = env("CRE_PROBE_OUT", "/tmp/cre_probe.txt")
    local shot_dir = env("CRE_PROBE_SHOT_DIR", "/tmp")
    local mode = env("CRE_PROBE_MODE", "hold")
    local pages = env("CRE_PROBE_PAGES", "1,2,3")
    local x = tonumber(env("CRE_PROBE_X", "100")) or 100
    local y = tonumber(env("CRE_PROBE_Y", "300")) or 300
    local step = tonumber(env("CRE_PROBE_STEP", "1.5")) or 1.5
    local start_delay = tonumber(env("CRE_PROBE_START_DELAY", "3")) or 3
    local shot_delay = tonumber(env("CRE_PROBE_SHOT_DELAY", "1.0")) or 1.0

    local file = io.open(out, "w")
    if file then
        file:write(string.format(
            "mode=%s pages=%s point=%d,%d\n",
            mode, tostring(pages), x, y
        ))
        file:close()
    end

    UIManager:scheduleIn(start_delay, function()
        local doc = self.ui.document
        -- Optional: reproduce the reader's "Style" menu choice, which is what
        -- decides between html5.css / epub.css / none for a given book.
        local css = env("CRE_PROBE_CSS", "")
        if css ~= "" and self.ui.typeset then
            self.ui.typeset:setStyleSheet(css)
        end
        -- Optional: drive one of the reader's typography sliders through the
        -- real handler, so the whole path (event -> setIntProperty -> relayout)
        -- is exercised. Format: name=value, e.g. word_expansion=10.
        local setting = env("CRE_PROBE_TYPOGRAPHY", "")
        if setting ~= "" and self.ui.font then
            local name, value = setting:match("^([%w_]+)=(%-?%d+)$")
            if name and value then
                value = tonumber(value)
                if name == "word_expansion" then
                    self.ui.font:onSetWordExpansion(value)
                elseif name == "word_spacing" then
                    self.ui.font:onSetWordSpacing({ value, 100 })
                elseif name == "cjk_width_scaling" then
                    self.ui.font:onSetCJKWidthScaling(value)
                end
            end
        end
        -- Optional: page or continuous ("scroll") view, through the reader's
        -- own handler, so the layout and the highlight mapping see it.
        local view = env("CRE_PROBE_VIEW", "")
        if view ~= "" and self.ui.view then
            self.ui.view:onSetViewMode(view)
        end
        local ok, info = pcall(function()
            local screen = require("device").screen
            local width, height = screen:getWidth(), screen:getHeight()
            local dpi = screen.getDPI and screen:getDPI() or 0
            local scale22 = screen.scaleBySize and screen:scaleBySize(22) or 22
            local viewport = self.ui.view and self.ui.view.dimensions
            local vw = viewport and viewport.w or 0
            local vh = viewport and viewport.h or 0
            return string.format(
                "screen=%dx%d dpi=%s scale22=%s viewport=%dx%d pages=%d",
                width, height, tostring(dpi), tostring(scale22), vw, vh,
                doc:getPageCount() or 0
            )
        end)
        if ok and info then
            local file = io.open(out, "a")
            if file then
                file:write(info .. "\n")
                file:write("mem " .. memory_text() .. "\n")
                file:close()
            end
        end
        -- Optional: time `CRE_PROBE_BENCH` screen turns through the reader's
        -- own handler, letting it paint between turns. Reports CPU time per
        -- turn (the emulator does all painting in software, so CPU time is the
        -- cost a device pays) and memory before/after.
        -- Optional: simulate finger panning in continuous view: many small
        -- scroll steps, each repainting the screen, the way a drag does.
        local pan = tonumber(env("CRE_PROBE_PAN", "0")) or 0
        if pan > 0 then
            local step = tonumber(env("CRE_PROBE_PAN_STEP", "40")) or 40
            UIManager:scheduleIn(0.2, function()
                self.ui:handleEvent(Event:new("GotoPage", page_list(pages, doc)[1]))
                UIManager:scheduleIn(0.8, function()
                    local rolling = self.ui.rolling
                    local cpu_start = os.clock()
                    local mem_start = memory_text()
                    local function step_pan(index)
                        if index > pan then
                            local cpu = os.clock() - cpu_start
                            self:append({ out = out }, string.format(
                                "pan view=%s steps=%d step=%dpx cpu=%.3fs per_step=%.2fms\n"
                                .. "  mem before %s\n  mem after  %s",
                                env("CRE_PROBE_VIEW", "as-is"), pan, step, cpu,
                                cpu * 1000 / pan, mem_start, memory_text()
                            ))
                            UIManager:quit()
                            return
                        end
                        if rolling then
                            rolling:_gotoPos(rolling.current_pos + step)
                        end
                        UIManager:scheduleIn(0.02, function() step_pan(index + 1) end)
                    end
                    step_pan(1)
                end)
            end)
            return
        end
        local bench = tonumber(env("CRE_PROBE_BENCH", "0")) or 0
        if bench > 0 then
            local bench_page = page_list(pages, doc)[1]
            UIManager:scheduleIn(0.2, function()
                self.ui:handleEvent(Event:new("GotoPage", bench_page))
                UIManager:scheduleIn(0.8, function()
                local cpu_start = os.clock()
                local mem_start = memory_text()
                local pages_start = doc:getCurrentPage()
                local function step(index)
                    if index > bench then
                        local cpu = os.clock() - cpu_start
                        local page_end = doc:getCurrentPage()
                        self:append({ out = out }, string.format(
                            "bench view=%s turns=%d pages %d->%d cpu=%.3fs per_turn=%.1fms\n"
                            .. "  mem before %s\n  mem after  %s",
                            env("CRE_PROBE_VIEW", "as-is"), bench, pages_start, page_end,
                            cpu, cpu * 1000 / bench, mem_start, memory_text()
                        ))
                        UIManager:quit()
                        return
                    end
                    if self.ui.rolling then
                        self.ui:handleEvent(Event:new("GotoViewRel", 1))
                    end
                    -- Return to the event loop so the reader paints this turn.
                    UIManager:scheduleIn(0.05, function() step(index + 1) end)
                end
                step(1)
                end)
            end)
            return
        end
        -- Does a TOC tap land where the entry says? This is the reader's own
        -- branch (`xpointer` when present, else the page), so an empty xpointer
        -- string shows up here as "page number right, jump does nothing".
        if mode == "toc" then
            local toc = doc:getToc() or {}
            self:append({ out = out }, string.format(
                "toc entries=%d pages=%d current=%d",
                #toc, doc:getPageCount(), doc:getCurrentPage()
            ))
            for index, item in ipairs(toc) do
                if index <= 3 or index == #toc then
                    self:append({ out = out }, string.format(
                        "  [%d] page=%s xpointer=%s title=%q",
                        index,
                        tostring(item.page),
                        item.xpointer and ("<string:" .. #tostring(item.xpointer) .. ">") or "nil",
                        tostring(item.title)
                    ))
                end
            end
            local item = toc[math.min(3, #toc)]
            if not item then
                self:append({ out = out }, "toc has no entries")
                UIManager:quit()
                return
            end
            self.ui:handleEvent(Event:new("GotoPage", 1))
            UIManager:scheduleIn(0.6, function()
                self.ui.link:addCurrentLocationToStack()
                if item.xpointer then
                    self.ui:handleEvent(Event:new("GotoXPointer", item.xpointer, item.xpointer))
                else
                    self.ui:handleEvent(Event:new("GotoPage", item.page))
                end
                UIManager:scheduleIn(1.2, function()
                    self:append({ out = out }, string.format(
                        "after tap: current=%d expected=%s branch=%s",
                        doc:getCurrentPage(), tostring(item.page),
                        item.xpointer and "xpointer" or "page"
                    ))
                    UIManager:quit()
                end)
            end)
            return
        end

        -- Do the reader's "Embedded Fonts" toggle and its font list work? This
        -- drives the real menu path (ReaderTypeset:onToggleEmbeddedFonts ->
        -- CreDocument:setEmbeddedFonts -> setIntProperty -> relayout), so it
        -- exercises the Lua binding, the property arm and the relayout, not just
        -- the engine.
        if mode == "fonts" then
            local ffiutil = require("ffi/util")
            local function names_text(list)
                local names = {}
                for name in ffiutil.orderedPairs(list or {}) do
                    names[#names + 1] = tostring(name)
                end
                return #names > 0 and table.concat(names, " | ") or "none"
            end
            local function is_pending()
                local inner = doc._document
                return inner and inner.hasPendingRerendering and inner:hasPendingRerendering() or false
            end
            self:append({ out = out }, string.format(
                "fonts list=%s pages=%d current=%d %s",
                names_text(doc:getEmbeddedFontList()), doc:getPageCount(),
                doc:getCurrentPage(), memory_text()
            ))
            if not (self.ui.typeset and self.ui.typeset.onToggleEmbeddedFonts) then
                self:append({ out = out }, "fonts no ReaderTypeset module")
                UIManager:quit()
                return
            end
            -- The setting is remembered per document and applied at open, so
            -- start from a known state.
            self.ui.typeset:onToggleEmbeddedFonts(false)
            self:append({ out = out }, string.format(
                "fonts toggled off pages=%d partial=%d %s",
                doc:getPageCount(), doc:getPartialRerenderingsCount(), memory_text()
            ))
            local samples = tonumber(env("CRE_PROBE_SAMPLES", "30")) or 30
            local function step(index, phase)
                UIManager:setDirty(self.ui.dialog, "full")
                UIManager:scheduleIn(0.2, function()
                    local pending = is_pending()
                    self:append({ out = out }, string.format(
                        "fonts %s t=%.1fs pages=%d current=%d pending=%s %s",
                        phase, index * 0.2, doc:getPageCount(), doc:getCurrentPage(),
                        tostring(pending), memory_text()
                    ))
                    if index >= samples or (not pending and index >= 2) then
                        if phase == "off" then
                            -- Back on again: the reader must reach the original
                            -- page table without a reopen.
                            self.ui.typeset:onToggleEmbeddedFonts(true)
                            step(1, "on")
                            return
                        end
                        UIManager:quit()
                        return
                    end
                    step(index + 1, phase)
                end)
            end
            step(1, "off")
            return
        end
        -- Does what the reader shows follow a settings change? The engine lays
        -- the rest of the book out in the background, so the page total keeps
        -- moving; Reader modules cache it (`footer.pages`, refreshed on
        -- "DocumentRerendered"/"TocReset"), so log what the footer has and what
        -- the engine says side by side.
        -- CRE_PROBE_TURN=1 turns a page per sample (what a reader does while
        -- the background pass runs); otherwise it only repaints, which is
        -- enough to make ReaderView call handlePartialRerendering.
        if mode == "footer" then
            local footer = self.ui.view and self.ui.view.footer
            local function footer_pages()
                return tostring(footer and footer.pages)
            end
            local function footer_text()
                local text = footer and footer.footer_text and footer.footer_text.text
                return text and ("%q"):format(text) or "none"
            end
            local function pending()
                local inner = doc._document
                if inner and inner.hasPendingRerendering then
                    return tostring(inner:hasPendingRerendering())
                end
                return "n/a"
            end
            local rerenderings = 0
            function Probe:onDocumentRerendered()
                rerenderings = rerenderings + 1
            end
            local delta = tonumber(env("CRE_PROBE_FONT_DELTA", "4")) or 4
            if self.ui.toc then
                -- Open the ToC once so its cache exists: the point of the test
                -- is whether the cache is dropped again when the pass ends.
                self.ui.toc:fillToc()
                local toc = self.ui.toc.toc or {}
                self:append({ out = out }, string.format(
                    "toc before: %d entries, last page %s",
                    #toc,
                    tostring(toc[#toc] and toc[#toc].page)
                ))
            end
            if self.ui.font then
                self.ui.font:onSetFontSize(self.ui.font.configurable.font_size + delta)
                -- The explicit poll, before anything reads a page: proves the
                -- binding exists and reports whether the pass is still running.
                local inner = doc._document
                local poll = inner and inner.pollPendingRerendering
                    and tostring(inner:pollPendingRerendering())
                    or "n/a"
                self:append({ out = out }, string.format(
                    "right after the change live=%d partial=%d poll=%s",
                    doc:getPageCount(), doc:getPartialRerenderingsCount(), poll
                ))
            end
            local samples = tonumber(env("CRE_PROBE_SAMPLES", "30")) or 30
            local function step(index)
                if env("CRE_PROBE_TURN", "0") == "1" and self.ui.rolling then
                    self.ui:handleEvent(Event:new("GotoViewRel", 1))
                else
                    UIManager:setDirty(self.ui.dialog, "full")
                end
                UIManager:scheduleIn(0.2, function()
                    self:append({ out = out }, string.format(
                        "t=%.1fs live=%d footer_pages=%s partial=%d current=%d pending=%s rerendered=%d text=%s",
                        index * 0.2, doc:getPageCount(), footer_pages(),
                        doc:getPartialRerenderingsCount(), doc:getCurrentPage(),
                        pending(), rerenderings,
                        footer_text()
                    ))
                    if index >= samples then
                        -- Is the ToC cache dropped once the pass ends? If it is,
                        -- opening the ToC rebuilds it with the final pages.
                        local toc_module = self.ui.toc
                        local cached = toc_module and toc_module.toc
                        local engine = doc:getToc() or {}
                        local last = engine[#engine]
                        local last_cached = cached and cached[#cached]
                        self:append({ out = out }, string.format(
                            "toc cache=%s entries=%d cached_last_page=%s engine_last_page=%s",
                            tostring(cached ~= nil),
                            #engine,
                            tostring(last_cached and last_cached.page),
                            tostring(last and last.page)
                        ))
                        UIManager:quit()
                        return
                    end
                    step(index + 1)
                end)
            end
            step(1)
            return
        end
        self:run_page(1, {
            mode = mode,
            pages = page_list(pages, doc),
            x = x,
            y = y,
            step = step,
            shot_delay = shot_delay,
            out = out,
            shot_dir = shot_dir,
        })
    end)
end

function Probe:append(config, text)
    local file = io.open(config.out, "a")
    if file then
        file:write(text .. "\n")
        file:close()
    end
end

function Probe:run_page(index, config)
    if index > #config.pages then
        UIManager:quit()
        return
    end
    local page = config.pages[index]
    -- Optional: keep the page the reader opened at, to see the first draw.
    if env("CRE_PROBE_NO_GOTO", "0") == "0" then
        self.ui:handleEvent(Event:new("GotoPage", page))
    end
    UIManager:scheduleIn(config.step, function()
        local ok, err = pcall(function()
            local doc = self.ui.document
            local mem_before = memory_text()
            -- Optional: turn N screens through the reader's own event, to
            -- check that navigation still works in the view mode KOReader was
            -- started with (the engine only renders pages).
            local turns = tonumber(env("CRE_PROBE_TURNS", "0")) or 0
            for _ = 1, turns do
                if self.ui.rolling then
                    self.ui:handleEvent(Event:new("GotoViewRel", 1))
                end
            end
            local screen = require("device").screen
            local pos = Geom:new{ x = config.x, y = config.y }
            local page_lines = {
                string.format(
                    "page=%d current=%d xp=%s",
                    page,
                    doc:getCurrentPage(),
                    tostring(doc:getPageXPointer(page))
                ),
                "  before " .. mem_before,
                "  after  " .. memory_text(),
            }

            if config.mode == "hold" then
                -- Go through the real long-press handler so this also tests
                -- the image-vs-word ordering in KOReader.
                self.ui.highlight:onHold({}, { pos = pos })
                page_lines[#page_lines + 1] = "  onHold sent"
                local selected = self.ui.highlight and self.ui.highlight.selected_text
                if selected then
                    local boxes = selected.sboxes or selected.pboxes or {}
                    local parts = {}
                    for _, box in ipairs(boxes) do
                        parts[#parts + 1] = string.format(
                            "p%s:y%s:h%s", tostring(box.page or 0),
                            tostring(math.floor(box.y or 0)),
                            tostring(math.floor((box.y1 or 0) - (box.y or 0)))
                        )
                    end
                    page_lines[#page_lines + 1] = string.format(
                        "  sel %q %s", (selected.text or ""):sub(1, 24), table.concat(parts, " ")
                    )
                else
                    page_lines[#page_lines + 1] = "  sel none"
                end
            elseif config.mode == "plain" then
                -- No lookup at all: GotoPage, wait, screenshot. Use this to
                -- tell "the page did not repaint" from "a lookup moved it".
            elseif config.mode == "gallery" then
                -- Dump the markup of this page so a browser can render the
                -- same content for a side-by-side comparison.
                local xp_start = doc:getPageXPointer(page)
                local xp_end = doc:getPageXPointer(page + 1)
                local html
                if xp_start and xp_end then
                    html = doc:getHTMLFromXPointers(xp_start, xp_end, 0x1001)
                elseif xp_start then
                    html = doc:getHTMLFromXPointer(xp_start, 0x1001, true)
                end
                if html then
                    write_file(string.format("%s/page-%d.html", config.shot_dir, page), html)
                    page_lines[#page_lines + 1] = string.format(
                        "  html=%d bytes", #html
                    )
                else
                    page_lines[#page_lines + 1] = "  html=none"
                end
            else
                local word = doc:getWordFromPosition({ x = config.x, y = config.y }, true)
                local image = doc:getImageFromPosition({ x = config.x, y = config.y }, true, true)
                page_lines[#page_lines + 1] = string.format(
                    "  word=%s image=%s",
                    word and word.word or "-",
                    image and "yes" or "-"
                )
                free_image(image)
            end

            UIManager:scheduleIn(config.shot_delay or 1.0, function()
                local top = top_widget()
                page_lines[#page_lines + 1] = string.format(
                    "  topmost=%s image_viewer=%s",
                    top and (top.name or top.id or tostring(top)) or "none",
                    top and top.image ~= nil and "yes" or "no"
                )
                screen:shot(string.format("%s/cre_probe_page%d.png", config.shot_dir, page))
                if top and top.image ~= nil and top ~= self.ui then
                    UIManager:close(top)
                end
                self:append(config, table.concat(page_lines, "\n"))
                self:run_page(index + 1, config)
            end)
        end)
        if not ok then
            self:append(config, "ERROR " .. tostring(err))
            logger.err("creprobe:", err)
            UIManager:quit()
        end
    end)
end

return Probe
