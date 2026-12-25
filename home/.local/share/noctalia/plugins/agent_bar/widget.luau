--!nonstrict
-- Agent Bar: calisan Claude Code ve Codex oturumlarini bar'da gosterir.
--
-- Veri kaynaklari:
--   ~/.claude/sessions/<pid>.json        Claude Code'un kendi oturum kaydi (ad + busy/idle)
--   $XDG_RUNTIME_DIR/agent-bar/*.json    hook/agent-bar-hook'un yazdigi ayrintili durum
--                                        (calisan arac, izin bekleme, bitti...) - Claude + Codex
--   ~/.codex/session_index.jsonl         Codex oturum (thread) adlari
--
-- Tikla (cip): o oturumun terminal penceresine odaklan.  Sag tik: kompakt/detayli.

local HOME = noctalia.expandPath("~")
local RUNTIME_DIR = (noctalia.getenv("XDG_RUNTIME_DIR") or "/run/user/1000") .. "/agent-bar"
local CLAUDE_SESSIONS = HOME .. "/.claude/sessions"
local CODEX_INDEX = HOME .. "/.codex/session_index.jsonl"
local FOCUS_HELPER = (noctalia.pluginDir() or ".") .. "/hook/focus-agent"

local FRAME_MS = 50 -- animasyon karesi (aktif oturum varken)
local IDLE_TICK_MS = 1000 -- hareket yokken
local SCAN_MS = 900 -- dosyalari yeniden okuma araligi
local DONE_FLASH_S = 20 -- "bitti" isareti bu kadar sure gorunur
local STALE_ACTIVE_S = 1800 -- hook'tan 30 dk ses yoksa aktif durumu dusur (kesilen tur)
local HIDE_IDLE_HOOK_S = 3600 -- yalnizca hook'la bilinen bosta oturumu 1 saat sonra gizle

-- Yerlesim (px): bar API'si genislik olcmedigi icin cip genisligi tahmin edilir
local CHIP_GAP = 8
local CHIP_BASE_W = 60 -- ad disindaki her sey: logo + durum + bosluklar
local TOOL_LABEL_W = 93 -- calisan arac adinin ekledigi en fazla genislik
local MORE_BADGE_W = 36 -- "+N" rozeti
local MIN_NAME_W = 50 -- ad bundan fazla kisalmaz; sigmayanlar +N olur

local STATE_ORDER = { waiting = 0, error = 1, tool = 2, thinking = 2, compacting = 2, done = 3, idle = 4 }
local ACTIVE = { tool = true, thinking = true, compacting = true, waiting = true }

local TOOL_GLYPHS = {
  Bash = "terminal-2", BashOutput = "terminal-2", shell = "terminal-2", exec_command = "terminal-2",
  local_shell = "terminal-2", unified_exec = "terminal-2", write_stdin = "terminal-2",
  Edit = "pencil", MultiEdit = "pencil", Write = "pencil", NotebookEdit = "pencil", apply_patch = "pencil",
  Read = "file-text", view_image = "file-text",
  Grep = "search", Glob = "search", LS = "search",
  WebFetch = "world", WebSearch = "world", web_search = "world",
  Task = "robot", Agent = "robot", spawn_agent = "robot",
  TodoWrite = "list-check", update_plan = "list-check",
}

local sessions = {} -- normalize edilmis, siralanmis liste
local lastScanMs = 0
local lastFrameMs = noctalia.nowMs()
local anim = {} -- key -> { rot = derece }
local codexNames = {}
local codexIndexMtime = -1
local compact = noctalia.state.get("agent_bar.compact") == true
local hoveredKey = nil -- fare hangi oturum cipinin uzerinde

-- ---------------------------------------------------------------- yardimcilar

local function readJson(path)
  local raw = noctalia.readFile(path)
  if not raw or raw == "" then
    return nil
  end
  local value = noctalia.json.decode(raw)
  if type(value) ~= "table" then
    return nil
  end
  return value
end

local function isAgentAlive(pid)
  if type(pid) ~= "number" or pid <= 1 then
    return false
  end
  local comm = noctalia.readFile("/proc/" .. math.floor(pid) .. "/comm")
  if not comm then
    return false
  end
  comm = noctalia.string.trim(comm)
  return comm == "claude" or comm == "codex"
end

local function basename(path)
  if type(path) ~= "string" or path == "" then
    return "?"
  end
  local trimmed = string.gsub(path, "/+$", "")
  if trimmed == HOME then
    return "~"
  end
  return string.match(trimmed, "([^/]+)$") or trimmed
end

local function shortTool(name)
  if type(name) ~= "string" or name == "" then
    return ""
  end
  local mcpTool = string.match(name, "^mcp__.-__(.+)$")
  return mcpTool or name
end

local function toolGlyph(name)
  if type(name) ~= "string" then
    return "tool"
  end
  if string.sub(name, 1, 5) == "mcp__" then
    return "plug"
  end
  return TOOL_GLYPHS[name] or "tool"
end

local function fmtElapsed(seconds)
  seconds = math.max(0, math.floor(seconds))
  if seconds < 60 then
    return seconds .. "sn"
  elseif seconds < 3600 then
    return string.format("%ddk %02dsn", seconds // 60, seconds % 60)
  end
  return string.format("%dsa %02ddk", seconds // 3600, (seconds % 3600) // 60)
end

local function loadCodexNames()
  local info = noctalia.fileInfo(CODEX_INDEX)
  if not info or info.mtime == codexIndexMtime then
    return
  end
  codexIndexMtime = info.mtime
  local raw = noctalia.readFile(CODEX_INDEX)
  if not raw then
    return
  end
  local names = {}
  for line in string.gmatch(raw, "[^\n]+") do
    local row = noctalia.json.decode(line)
    if type(row) == "table" and row.id and type(row.thread_name) == "string" and row.thread_name ~= "" then
      names[row.id] = row.thread_name
    end
  end
  codexNames = names
end

-- ---------------------------------------------------------------- tarama

local function hookDisplayState(h, nowS)
  local st = h.state or "idle"
  local ts = tonumber(h.ts) or 0
  if (st == "thinking" or st == "tool" or st == "compacting") and nowS - ts > STALE_ACTIVE_S then
    return "idle"
  end
  return st
end

-- Claude: oturum dosyasindaki busy/idle esas alinir, hook ayrinti ekler.
local function claudeState(s, h, nowS)
  local hs = h and hookDisplayState(h, nowS) or nil
  local hts = h and (tonumber(h.ts) or 0) or 0
  local statusAt = (tonumber(s.statusUpdatedAt) or 0) / 1000
  if s.status == "busy" then
    if hs == "tool" or hs == "waiting" or hs == "compacting" then
      return hs
    end
    return "thinking"
  elseif s.status == "idle" or s.status == nil then
    if hs == "waiting" and hts >= statusAt - 1 then
      return "waiting"
    end
    if hs == "done" or hs == "error" then
      return hs
    end
    return "idle"
  end
  return "waiting" -- bilinmeyen durum (or. izin/girdi bekliyor)
end

local function scan()
  local nowS = noctalia.nowMs() / 1000
  local list = {}

  -- hook durum dosyalari
  local hooks = {}
  local files = noctalia.listDir(RUNTIME_DIR)
  if files then
    for _, f in files do
      if string.sub(f, -5) == ".json" then
        local h = readJson(RUNTIME_DIR .. "/" .. f)
        if h and h.session_id and h.agent then
          h._file = f
          hooks[h.agent .. ":" .. h.session_id] = h
        end
      end
    end
  end

  -- Claude oturumlari (Claude Code'un kendi kaydi)
  local seenKeys, claudePids = {}, {}
  local cfiles = noctalia.listDir(CLAUDE_SESSIONS)
  if cfiles then
    for _, f in cfiles do
      if string.match(f, "^%d+%.json$") then
        local s = readJson(CLAUDE_SESSIONS .. "/" .. f)
        if s and s.sessionId and isAgentAlive(s.pid) then
          local key = "claude:" .. s.sessionId
          local h = hooks[key]
          seenKeys[key] = true
          claudePids[s.pid] = true
          local state = claudeState(s, h, nowS)
          local statusAt = (tonumber(s.statusUpdatedAt) or 0) / 1000
          local started = (h and tonumber(h.started)) or statusAt
          table.insert(list, {
            key = key,
            agent = "claude",
            pid = s.pid,
            name = (type(s.name) == "string" and s.name ~= "") and s.name or basename(s.cwd),
            cwd = s.cwd,
            state = state,
            tool = h and h.tool or "",
            detail = h and h.detail or "",
            prompt = h and h.prompt or nil,
            started = started,
            doneAt = h and tonumber(h.done_at) or statusAt,
            activity = math.max(statusAt, h and tonumber(h.ts) or 0),
          })
        end
      end
    end
  end

  -- Yalnizca hook'la bilinen oturumlar (Codex, ya da kaydi olmayan Claude)
  local quietByPid = {}
  for key, h in hooks do
    if not seenKeys[key] then
      local alive = isAgentAlive(h.pid)
      if not alive then
        noctalia.removeFile(RUNTIME_DIR .. "/" .. h._file) -- surec olmus: temizle
      elseif not (h.agent == "claude" and claudePids[h.pid]) then -- /clear sonrasi eski Claude kimligi
        local state = hookDisplayState(h, nowS)
        local ts = tonumber(h.ts) or 0
        local name = h.agent == "codex" and codexNames[h.session_id] or nil
        local entry = {
          key = key,
          agent = h.agent,
          pid = h.pid,
          name = name or basename(h.cwd),
          cwd = h.cwd,
          state = state,
          tool = h.tool or "",
          detail = h.detail or "",
          prompt = h.prompt,
          started = tonumber(h.started) or ts,
          doneAt = tonumber(h.done_at) or ts,
          activity = ts,
        }
        if ACTIVE[state] or state == "error" then
          table.insert(list, entry)
        elseif nowS - ts < HIDE_IDLE_HOOK_S then
          -- ayni surecte (or. /new) birden fazla sessiz oturum varsa yalnizca en yenisi
          local prev = quietByPid[h.pid]
          if not prev or prev.activity < ts then
            quietByPid[h.pid] = entry
          end
        end
      end
    end
  end
  for _, entry in quietByPid do
    table.insert(list, entry)
  end

  -- "bitti" isareti bir sure sonra bosta'ya doner
  for _, s in list do
    if s.state == "done" and nowS - (s.doneAt or 0) > DONE_FLASH_S then
      s.state = "idle"
    end
  end

  table.sort(list, function(a, b)
    local oa, ob = STATE_ORDER[a.state] or 9, STATE_ORDER[b.state] or 9
    if oa ~= ob then
      return oa < ob
    end
    return (a.activity or 0) > (b.activity or 0)
  end)
  sessions = list
end

-- ---------------------------------------------------------------- cizim

local function stateText(s)
  if s.state == "tool" then
    local t = shortTool(s.tool)
    return noctalia.tr("state.tool", { tool = t ~= "" and t or "?" })
  end
  return noctalia.tr("state." .. s.state)
end

local function tooltipFor(s, nowS)
  local agentName = s.agent == "claude" and "Claude Code" or "Codex"
  local lines = { agentName .. " · " .. s.name }
  local line2 = stateText(s)
  if s.detail and s.detail ~= "" and (s.state == "tool" or s.state == "waiting" or s.state == "error") then
    line2 ..= " — " .. s.detail
  end
  if ACTIVE[s.state] and s.started and s.started > 0 then
    line2 ..= "  ·  " .. fmtElapsed(nowS - s.started)
  end
  table.insert(lines, line2)
  if s.prompt and s.prompt ~= "" then
    table.insert(lines, "› " .. s.prompt)
  end
  if type(s.cwd) == "string" and s.cwd ~= "" then
    local cwd = s.cwd
    if string.sub(cwd, 1, #HOME) == HOME then
      cwd = "~" .. string.sub(cwd, #HOME + 1)
    end
    table.insert(lines, cwd)
  end
  return table.concat(lines, "\n")
end

-- Logo animasyonu: dusunurken yavas doner, arac calisirken hizli doner,
-- beklerken nabiz gibi atar, bitince "pop" yapar, bostayken soluk durur.
local function logoAnim(s, a, t, dt, nowS)
  local scale, opacity = 1, 1
  if s.state == "thinking" then
    a.rot = (a.rot + 110 * dt) % 360
    scale = 1 + 0.07 * math.sin(t * 3.2)
  elseif s.state == "tool" then
    a.rot = (a.rot + 280 * dt) % 360
  elseif s.state == "compacting" then
    a.rot = (a.rot - 220 * dt) % 360
    scale = 0.85 + 0.1 * math.sin(t * 5)
  elseif s.state == "waiting" then
    scale = 1 + 0.2 * math.abs(math.sin(t * 3.5))
  elseif s.state == "done" then
    local p = math.clamp((nowS - (s.doneAt or 0)) / 0.6, 0, 1)
    scale = 1 + 0.35 * math.sin(p * math.pi) -- bir kez buyuyup geri doner
  elseif s.state == "error" then
    opacity = 0.6 + 0.4 * math.abs(math.sin(t * 2))
  else
    opacity = 0.55
  end
  return a.rot, scale, opacity
end

local function logoNode(s, rot, scale, opacity)
  if s.agent == "claude" then
    return ui.image({ path = "assets/claude.svg", width = 15, height = 15, rotation = rot, scale = scale, opacity = opacity })
  end
  return ui.glyph({ name = "brand-openai", size = 15, rotation = rot, scale = scale, opacity = opacity })
end

local function statusNode(s, t, showTool)
  local st = s.state
  if st == "thinking" then
    -- dalga gibi ziplayan uc nokta
    local dots = {}
    for i = 1, 3 do
      local wave = math.max(0, math.sin(t * 6.5 - i * 0.9))
      table.insert(dots, ui.box({
        width = 4, height = 4, radius = 2, fill = "primary",
        translateY = -3 * wave, opacity = 0.45 + 0.55 * wave,
      }))
    end
    return ui.row({ gap = 2, align = "center", paddingH = 1 }, dots)
  elseif st == "tool" then
    local kids = {
      ui.glyph({ name = toolGlyph(s.tool), size = 13, color = "primary", translateY = 1.5 * math.sin(t * 7) }),
    }
    if showTool then
      table.insert(kids, ui.label({ text = shortTool(s.tool), fontSize = 10, color = "primary", maxLines = 1, maxWidth = 90 }))
    end
    return ui.row({ gap = 3, align = "center" }, kids)
  elseif st == "waiting" then
    return ui.glyph({ name = "hand-stop", size = 13, color = "error", opacity = 0.35 + 0.65 * math.abs(math.sin(t * 4)), rotation = 12 * math.sin(t * 8) })
  elseif st == "compacting" then
    return ui.glyph({ name = "archive", size = 13, color = "primary", opacity = 0.5 + 0.5 * math.abs(math.sin(t * 3)) })
  elseif st == "done" then
    return ui.glyph({ name = "circle-check", size = 13, color = "primary" })
  elseif st == "error" then
    return ui.glyph({ name = "alert-triangle", size = 13, color = "error" })
  end
  return nil
end

local function chip(s, t, dt, nowS, nameWidth, showTool)
  local a = anim[s.key]
  if not a then
    a = { rot = 0 }
    anim[s.key] = a
  end
  local rot, scale, opacity = logoAnim(s, a, t, dt, nowS)
  local kids = { logoNode(s, rot, scale, opacity) }

  local showName = not compact or s.state == "waiting"
  if showName then
    table.insert(kids, ui.label({
      text = s.name, maxLines = 1, maxWidth = nameWidth,
      opacity = (s.state == "idle") and 0.6 or 1,
    }))
  end
  local status = statusNode(s, t, showTool)
  if status then
    table.insert(kids, status)
  end

  -- Her oturum kendi cercevesi olan ayri bir "buton"
  local hovered = hoveredKey == s.key
  local fill, border
  if s.state == "waiting" then
    fill = string.format("error/%.2f", 0.12 + 0.12 * math.abs(math.sin(t * 3.5)))
    border = "error/0.55"
  elseif s.state == "tool" or s.state == "thinking" or s.state == "compacting" then
    fill = hovered and "primary/0.22" or "primary/0.12"
    border = "primary/0.40"
  else
    fill = hovered and "on_surface/0.16" or "on_surface/0.07"
    border = "on_surface/0.18"
  end

  return ui.row({
    key = s.key,
    gap = 5, align = "center", paddingH = 8, radius = 9,
    fill = fill, border = border, borderWidth = 1,
    tooltip = tooltipFor(s, nowS),
    onHover = "onChipHover",
    onClick = "onChipClick",
  }, kids)
end

-- Kac cip sigar ve adlar ne kadar genis olabilir? Yalnizca oturum sayisina bakar;
-- boylece durumlar degistikce cipler surekli genisleyip daralmaz.
local function layout(count)
  local maxWidth = noctalia.getConfig("max_width") or 1020
  local nameMax = noctalia.getConfig("name_max_width") or 160
  local minName = math.min(MIN_NAME_W, nameMax)
  local showTool = not compact and noctalia.getConfig("show_tool_name") ~= false

  local visible = count
  local avail = maxWidth
  if count * (CHIP_BASE_W + minName + CHIP_GAP) - CHIP_GAP > maxWidth then
    avail = maxWidth - MORE_BADGE_W - CHIP_GAP
    visible = math.max(1, (avail + CHIP_GAP) // (CHIP_BASE_W + minName + CHIP_GAP))
  end
  local perChip = (avail + CHIP_GAP) / visible - CHIP_GAP - CHIP_BASE_W
  if showTool and perChip - TOOL_LABEL_W < nameMax then
    showTool = false -- yer dar: arac adi yerine yalnizca simgesi
  end
  return visible, math.floor(math.clamp(perChip, minName, nameMax)), showTool
end

local function render(dt)
  local nowMs = noctalia.nowMs()
  local nowS = nowMs / 1000
  local t = nowMs / 1000

  local shown = {}
  local showIdle = noctalia.getConfig("show_idle")
  for _, s in sessions do
    if showIdle or s.state ~= "idle" then
      table.insert(shown, s)
    end
  end

  if #shown == 0 then
    barWidget.setVisible(false)
    return false
  end
  barWidget.setVisible(true)

  local maxN, nameWidth, showTool = layout(#shown)
  local kids, animating = {}, false
  local liveKeys = {}
  for i, s in shown do
    if i > maxN then
      break
    end
    liveKeys[s.key] = true
    table.insert(kids, chip(s, t, dt, nowS, nameWidth, showTool))
    if s.state ~= "idle" then
      animating = true
    end
  end
  if #shown > maxN then
    local rest = {}
    for i = maxN + 1, #shown do
      table.insert(rest, tooltipFor(shown[i], nowS))
    end
    table.insert(kids, ui.row({
      paddingH = 5, radius = 8, fill = "on_surface/0.08", align = "center",
      tooltip = table.concat(rest, "\n\n"),
    }, {
      ui.label({ text = "+" .. (#shown - maxN), fontSize = 11, fontWeight = "bold" }),
    }))
  end
  for key in anim do
    if not liveKeys[key] then
      anim[key] = nil
    end
  end

  local container = barWidget.isVertical() and ui.column or ui.row
  barWidget.render(container({ gap = CHIP_GAP, align = "center" }, kids))
  return animating
end

-- ---------------------------------------------------------------- yasam dongusu

function update()
  local nowMs = noctalia.nowMs()
  local dt = math.clamp((nowMs - lastFrameMs) / 1000, 0, 0.25)
  lastFrameMs = nowMs

  if nowMs - lastScanMs >= SCAN_MS then
    lastScanMs = nowMs
    loadCodexNames()
    scan()
  end

  local animating = render(dt)
  noctalia.setUpdateInterval(animating and FRAME_MS or IDLE_TICK_MS)
end

function onChipHover(state, key)
  if state == "true" then
    hoveredKey = key
  elseif hoveredKey == key then
    hoveredKey = nil
  end
  render(0)
end

-- Cipe tiklaninca: o oturumun terminal penceresini one getir (gerekirse workspace degistirir)
function onChipClick(arg)
  local key = hoveredKey
  if type(arg) == "string" and string.find(arg, ":", 1, true) then
    key = arg
  end
  for _, s in sessions do
    if s.key == key and s.pid then
      noctalia.runAsync({ "python3", "-S", FOCUS_HELPER, tostring(math.floor(s.pid)) })
      return
    end
  end
end

function onRightClick()
  compact = not compact
  noctalia.state.set("agent_bar.compact", compact)
  render(0)
end

-- `noctalia msg plugin local/agent_bar:agents all refresh` ile aninda yenile
function onIpc(event, _payload)
  if event == "refresh" then
    lastScanMs = 0
    update()
  end
end
