--!nonstrict
-- Mullvad VPN: bar'da baglanti durumu, sunucu ve cikis IP'si.
--   Sol tik: baglan / baglantiyi kes.   Sag tik: kompakt / detayli gorunum.
--   Veri: `mullvad status --json` (birkac saniyede bir).

local POLL_MS = 3000
local FRAME_MS = 50

local status = nil -- son okunan JSON (table) ya da nil
local daemonDown = false
local inFlight = false
local busy = false -- baglan/kes komutu calisiyor
local lastPollMs = 0
local compact = noctalia.state.get("mullvad.compact") == true
local hovered = false

-- ---------------------------------------------------------------- veri

local function poll()
  if inFlight then
    return
  end
  inFlight = true
  noctalia.runAsync({ "mullvad", "status", "--json" }, function(res)
    inFlight = false
    if type(res) ~= "table" or tonumber(res.exitCode) ~= 0 or not res.stdout or res.stdout == "" then
      daemonDown = true
      status = nil
    else
      local v = noctalia.json.decode(res.stdout)
      daemonDown = type(v) ~= "table"
      status = daemonDown and nil or v
    end
    render()
  end)
end

local function stateName()
  if daemonDown then
    return "daemon"
  end
  return status and status.state or "unknown"
end

local function loc()
  return status and status.details and status.details.location or {}
end

local function endpoint()
  return status and status.details and status.details.endpoint or {}
end

-- ---------------------------------------------------------------- metin

local FEATURE_NAMES = {
  QuantumResistance = "Kuantum dayanıklı",
  LanSharing = "Yerel ağ paylaşımı",
  Multihop = "Multihop",
  Daita = "DAITA",
  Udp2Tcp = "UDP-over-TCP",
  Shadowsocks = "Shadowsocks",
  Quic = "QUIC",
  Lwo = "LWO",
  LockdownMode = "Kilit modu",
  CustomDns = "Özel DNS",
  DnsContentBlockers = "DNS engelleyici",
  SplitTunneling = "Bölünmüş tünel",
  ServerIpOverride = "IP geçersiz kılma",
  CustomMtu = "Özel MTU",
}

local function tooltip()
  local st = stateName()
  if st == "daemon" then
    return "Mullvad servisine ulaşılamıyor\n(mullvad-daemon çalışmıyor olabilir)"
  end
  local l, e = loc(), endpoint()
  local lines = {}
  if st == "connected" then
    table.insert(lines, "Mullvad VPN · Bağlı")
  elseif st == "connecting" then
    table.insert(lines, "Mullvad VPN · Bağlanıyor…")
  elseif st == "disconnecting" then
    table.insert(lines, "Mullvad VPN · Bağlantı kesiliyor…")
  elseif st == "error" then
    table.insert(lines, "Mullvad VPN · Hata (trafik engellenmiş olabilir)")
  else
    table.insert(lines, "Mullvad VPN · Bağlı değil")
  end

  if st == "connected" or st == "connecting" then
    if l.hostname then
      table.insert(lines, "Sunucu:  " .. l.hostname)
    end
    if l.entry_hostname then
      table.insert(lines, "Giriş:  " .. l.entry_hostname .. (l.entry_city and (" (" .. l.entry_city .. ")") or ""))
    end
    if l.city or l.country then
      table.insert(lines, "Konum:  " .. table.concat({ l.city or "?", l.country or "?" }, ", "))
    end
    if l.ipv4 then
      table.insert(lines, "Çıkış IPv4:  " .. l.ipv4)
    end
    if l.ipv6 then
      table.insert(lines, "Çıkış IPv6:  " .. l.ipv6)
    end
    if e.address then
      table.insert(lines, "Uç nokta:  " .. e.address .. " / " .. string.upper(e.protocol or "?"))
    end
    local feats = status.details and status.details.feature_indicators
    if type(feats) == "table" and #feats > 0 then
      local names = {}
      for _, f in feats do
        table.insert(names, FEATURE_NAMES[f] or f)
      end
      table.insert(lines, "Özellikler:  " .. table.concat(names, ", "))
    end
  elseif l.ipv4 or l.country then
    table.insert(lines, "Görünen konum:  " .. (l.country or "?") .. (l.ipv4 and ("  ·  " .. l.ipv4) or ""))
  end

  table.insert(lines, "")
  table.insert(lines, (st == "connected" or st == "connecting") and "Sol tık: bağlantıyı kes" or "Sol tık: bağlan")
  table.insert(lines, "Sağ tık: kompakt / detaylı")
  return table.concat(lines, "\n")
end

-- ---------------------------------------------------------------- cizim

function render()
  local st = stateName()
  local t = noctalia.nowMs() / 1000
  local l = loc()
  local animating = false

  local color, label, fill, border
  local spinning = false
  if st == "connected" then
    color = "primary"
    local server = l.hostname or "?"
    local ip = l.ipv4 or l.ipv6 or ""
    if compact then
      label = string.upper(string.match(server, "^(%a+)%-") or server)
    else
      label = server .. (ip ~= "" and ("  ·  " .. ip) or "")
    end
    fill = hovered and "primary/0.22" or "primary/0.12"
    border = "primary/0.40"
  elseif st == "connecting" or st == "disconnecting" or busy then
    color = "primary"
    spinning = true
    label = (st == "disconnecting") and "Kesiliyor…" or "Bağlanıyor…"
    if compact then
      label = nil
    end
    fill = hovered and "primary/0.18" or "primary/0.08"
    border = "primary/0.30"
    animating = true
  elseif st == "daemon" or st == "unknown" then
    color = "error"
    label = not compact and "Mullvad yok" or nil
    fill = hovered and "error/0.22" or "error/0.12"
    border = "error/0.50"
  else -- disconnected / error
    color = "error"
    label = not compact and ((st == "error") and "VPN hata" or "VPN kapalı") or nil
    fill = string.format("error/%.2f", (hovered and 0.22 or 0.10) + 0.06 * math.abs(math.sin(t * 2)))
    border = "error/0.55"
    animating = true
  end

  local kids = {
    ui.image({
      path = "assets/mullvad.png", width = 16, height = 16,
      opacity = (st == "connected") and 1 or 0.55,
      rotation = spinning and ((t * 360) % 360) or 0,
    }),
  }
  if label then
    table.insert(kids, ui.label({ text = label, maxLines = 1, fontSize = 11, color = (color == "error") and "error" or nil }))
  end

  barWidget.render(ui.row({
    gap = 5, align = "center", paddingH = 8, radius = 9,
    fill = fill, border = border, borderWidth = 1,
    tooltip = tooltip(),
    onHover = "onHover",
    onClick = "onToggle",
  }, kids))

  noctalia.setUpdateInterval(animating and FRAME_MS or 1000)
end

-- ---------------------------------------------------------------- yasam dongusu

function update()
  local now = noctalia.nowMs()
  local st = stateName()
  local interval = (st == "connecting" or st == "disconnecting" or busy) and 800 or POLL_MS
  if now - lastPollMs >= interval then
    lastPollMs = now
    poll()
  end
  render()
end

function onHover(state)
  hovered = state == "true" or state == true
  render()
end

function onToggle()
  if busy then
    return
  end
  local st = stateName()
  local cmd = (st == "connected" or st == "connecting") and "disconnect" or "connect"
  busy = true
  render()
  noctalia.runAsync({ "mullvad", cmd }, function(_res)
    busy = false
    lastPollMs = 0
    poll()
  end)
end

function onClick()
  onToggle()
end

function onRightClick()
  compact = not compact
  noctalia.state.set("mullvad.compact", compact)
  render()
end

function onIpc(event, _payload)
  if event == "refresh" then
    lastPollMs = 0
    poll()
  end
end

poll()
