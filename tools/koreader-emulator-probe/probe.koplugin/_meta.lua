local _ = require("gettext")
return {
    fullname = _("CRE emulator probe"),
    description = _([[
Development-only probe: navigates pages, simulates long-press, logs image/word hit-testing, and saves screenshots.

Controlled by CRE_PROBE_* environment variables; see tools/koreader-emulator-probe/README.md.]]),
}
