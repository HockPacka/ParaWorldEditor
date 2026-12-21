# Bezgelor mit dem ParaWorldEditor benutzen

Stand 2026-12-21. Der Adapter ist `tools/bezgelor_sync.py` (siehe Plan 10f). Er ist gegen ein Scratch-Verzeichnis
getestet, noch nicht gegen einen laufenden Bezgelor. Die Schritte 1-3 bereiten Bezgelor vor, Schritt 4 verbindet den Editor.

> Schneller Weg: Der Editor macht Schritt 2 (Daten extrahieren) und das Eintragen der Ordner selbst. In den Einstellungen
> unter "Setup" den eigenen WildStar-Ordner und den Bezgelor-Ordner wählen und "Prepare Bezgelor data" drücken.
> Die folgenden Schritte sind der Weg von Hand.

## 1. Voraussetzungen (aus bezgelor/README.md)

- Dein WildStar-Client (Build 16042) mit dem Ordner `Patch` (`ClientData.index`, `ClientDataEN.index` und die `.archive`).
- Erlang 28.5.0.7 und Elixir 1.19.6 (`mise install` im Ordner `bezgelor`).
- PostgreSQL 16 (`docker-compose.yml` startet eines auf Port 5433, `scripts/setup.sh` nutzt Docker).
- Python 3.8 oder neuer. Die Skripte in `bezgelor/scripts/*.sh` sind Shell-Skripte: unter Windows aus WSL oder Git Bash starten.

## 2. Spieldaten einmal extrahieren

Aus dem Ordner `bezgelor`, mit dem ORIGINAL-Client (nicht dem WildStarDebug-Ordner des Editors):

```powershell
python -I tools/extract/extract_all.py --client-dir "<Client>/Patch" --out "$env:USERPROFILE/.local/share/bezgelor/data" --terrain --terrain-out "$env:USERPROFILE/.local/share/bezgelor/terrain"
```

Das dauert ein paar Minuten und legt die JSON-Tabellen (Datenordner) und die Retail-Terraindateien `<Map>.bzt/.bzz`
(Terrain-Ordner) an. Die Retail-Terraindateien bleiben danach unberührt, der Editor schreibt nur seine eigenen Karten.
Der `--terrain`-Schritt braucht den Archiv-Extraktor von Bezgelor (siehe `tools/extract/README.md`); ohne ihn laufen die
Tabellen trotzdem, nur Höhen und Zonen der Retail-Karten fehlen.

## 3. Bezgelor starten

```bash
cd bezgelor
./scripts/setup.sh    # Datenbank, Abhängigkeiten, Migration
./scripts/start.sh    # Auth 6600, Realm 23115, World 24000, Portal 4000
```

Account unter http://localhost:4000/register anlegen und mit dem Link unter http://localhost:4000/dev/mailbox bestätigen.
Der Client verbindet sich mit `bezgelor/tools/Bezgelor Launcher.bat` (Pfad zum `Client64` darin eintragen).

## 4. Editor auf Bezgelor stellen

`paraworld_server.json` im Repository-Ordner (oder im Editor: Einstellungen, Serverordner wählen):

```json
{
  "kind": "bezgelor",
  "folder": "<repository>",
  "data": "C:/Users/<du>/.local/share/bezgelor/data",
  "terrain": "C:/Users/<du>/.local/share/bezgelor/terrain"
}
```

`data` und `terrain` sind optional (sonst `BEZGELOR_DATA_DIR`, `BEZGELOR_TERRAIN_DIR`, dann `~/.local/share/bezgelor/...`).
Sie müssen dieselben Ordner sein, aus denen der laufende Bezgelor liest.

## 5. Arbeitsablauf

1. Karte im Editor ändern und speichern. Der Editor ruft `tools/server_sync.py` auf. Das schreibt die neue Welt in
   `World.tbl`, packt die Client-Dateien und übergibt an Bezgelor: geänderte Tabellen als JSON und für jede geänderte
   Karte `<Map>.bzt/.bzz` (mit Marker `<Map>.paraworld`).
2. In der Statuszeile steht "restart the world server": Bezgelor liest seine Dateien beim Start. Weltserver neu starten.
3. Im Spiel teleportieren (Weltnummer der Karte steht in `World.tbl`, ParaWorldTest = 3539).

Von Hand ohne Editor: `python tools\server_sync.py --client WildStarDebug` (nach Bezgelor-Konfiguration). Mit `--no-pack`
bleibt das Client-Archiv unberührt, wenn das Spiel läuft.

## Neustart aus dem Editor

Der Server-Menüpunkt "Restart world server" ruft `tools/restart_server.py`. Bei Bezgelor führt das `scripts/stop.sh` und
`scripts/start-bg.sh` aus (ein Erlang-Prozess hält Auth, Realm und Welt, es startet also alles neu; ein sauberes Stoppen
speichert die Spieler) und wartet, bis Port 24000 antwortet. Dafür muss `bash` im Pfad sein (Git Bash oder WSL). Anderer Weg:
in `paraworld_server.json` einen Befehl eintragen, z. B. `"restart": "wsl -e bash -c 'cd /mnt/d/x/bezgelor && ./scripts/stop.sh && ./scripts/start-bg.sh'"`.
Der Play-Knopf startet bei Bezgelor nur den Client (nach dem Sync) und warnt, wenn Port 24000 nicht antwortet.

## Bekannte Grenzen

- Nur Tabellen aus `SERVER_TABLES` (`tools/ws_mods.py`) und Terrain/Zonen werden übergeben. Spawns, Objekte und Quests
  einer neuen Welt kennt Bezgelor erst, wenn sie in dessen eigenen Dateien stehen (nicht Teil dieses Adapters).
- Eine Terraindatei, die schon existiert und nicht von uns stammt, wird nie überschrieben.
- Server-Code von NexusForever und Bezgelor wird nicht verändert.
