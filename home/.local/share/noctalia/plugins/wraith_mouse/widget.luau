--!nonstrict
-- Wraith W1 mouse pili. Veriyi wraith-deck servisi yazar; mouse uykudayken
-- son bilinen deger gorunur, dock takili degilse widget bos kalir.

local FILE = (noctalia.getenv("XDG_RUNTIME_DIR") or "/run/user/1000") .. "/wraith-deck.json"
local LOW = 20
local lastRaw = nil

local function draw(raw)
  local v = (raw and raw ~= "") and noctalia.json.decode(raw) or nil
  if type(v) ~= "table" or type(v.level) ~= "number" then
    barWidget.setVisible(false)
    return
  end
  barWidget.setVisible(true)
  local level = math.floor(v.level)
  local charging = v.charging == true
  local color = (level <= LOW and not charging) and "error" or nil
  local kids = {
    ui.glyph({ name = "mouse", size = 14, color = color }),
    ui.label({ text = level .. "%", maxLines = 1, fontSize = 11, color = color }),
  }
  if charging then
    table.insert(kids, ui.glyph({ name = "bolt", size = 12, color = "primary" }))
  end
  barWidget.render(ui.row({
    gap = 3, align = "center",
    tooltip = "Wraith W1 mouse\nPil: %" .. level .. (charging and " (şarj oluyor)" or ""),
  }, kids))
end

function update()
  local raw = noctalia.readFile(FILE) or ""
  if raw ~= lastRaw then
    lastRaw = raw
    draw(raw)
  end
end

noctalia.setUpdateInterval(3000)
update()
