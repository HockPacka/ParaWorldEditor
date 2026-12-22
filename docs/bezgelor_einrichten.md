# Bezgelor mit dem ParaWorldEditor benutzen

Stand 2026-12-22. Der Editor kümmert sich um alles, was Karten, Tabellen und NPCs betrifft. Am Server, an seinem Code und an
seinen Einstellungen wird nichts verändert; es kommen nur Datendateien dazu.

## Einmal einrichten

1. Bezgelor installieren wie in seiner README beschrieben (Erlang und Elixir über `mise install`, Datenbank über Docker,
   `mix setup`). Docker Desktop muss laufen.
2. Im Editor unter File > Settings den WildStar-Ordner und den Bezgelor-Ordner wählen und "Prepare Bezgelor data" drücken.
   Das holt die Tabellen und das Gelände aller Originalkarten aus dem Client (einige Minuten, mehrere GB).
3. Play drücken. Der Editor startet Datenbank und Bezgelor in einem eigenen Fenster und danach das Spiel.
4. Account unter http://localhost:4000/register anlegen und mit dem Link unter http://localhost:4000/dev/mailbox bestätigen.
   Mit E-Mail und Passwort im Spiel anmelden.

Die Anmeldung des Spiels braucht die alte Verschlüsselung RC4. Erlang für Windows bringt das nötige OpenSSL-Modul nicht mit
(Fehler "Cipher not supported in this libcrypto version"). Der Editor nimmt beim Start das aus Git für Windows; Git muss also
installiert sein. Ein von Hand gestarteter Bezgelor hat dieses Modul nicht.

Ein Bezgelor, der von Hand gestartet wurde, muss einmal beendet werden (`System.stop()` in seinem Fenster). Der Editor beendet
nur Server, die er selbst gestartet hat.

## Was der Editor beim Speichern und bei Play tut

| Was | Wohin | Werkzeug |
| --- | --- | --- |
| neue Karte | Zeile in `World.tbl` (Client) und `World.json` (Server) | `register_world.py`, `bezgelor_sync.py` |
| Gelände und Zonen | `<Map>.bzt` und `<Map>.bzz` im Terrain-Ordner | `bezgelor_sync.py` |
| NPCs | `creature_spawns.json` im Datenordner, eigene Änderungen in `paraworld_npcs.json` | Editor |
| Client | `ClientData.archive` der Spielkopie | `ws_mods.py` |
| Server | Play startet ihn oder startet ihn neu, wenn er den letzten Stand noch nicht gelesen hat | `bezgelor_server.py` |

Bei Originalkarten bleiben alle Kacheln des Clients erhalten, die geänderten werden darübergelegt.
Server > Check zeigt, ob Client und Server zusammenpassen.

## Ordner

Ohne Angabe nimmt der Editor `BEZGELOR_DATA_DIR`, dann `~/.local/share/bezgelor/data`, dann `bezgelor/data`, je nachdem, wo die
Daten liegen. Er gibt dem Server beim Start die Ordner über `BEZGELOR_DATA_DIR` und `BEZGELOR_TERRAIN_DIR` mit.
Feste Ordner stehen bei Bedarf in `paraworld_server.json`:

```json
{ "kind": "bezgelor", "folder": "D:/pfad/zu/bezgelor", "data": "D:/pfad/data", "terrain": "D:/pfad/terrain" }
```

## Von Hand

```powershell
python tools/bezgelor_server.py ready
python tools/bezgelor_server.py stop
python tools/server_sync.py --client WildStarDebug
python tools/check_sync.py
```

## Grenzen

- `scripts/stop.sh` von Bezgelor findet unter Windows den Server nicht und beendet nur die Datenbank. Der Editor benutzt es nicht.
- Übergeben werden die Tabellen aus `SERVER_TABLES` (`tools/ws_mods.py`), Gelände, Zonen und NPCs. Quests und Objekte einer
  neuen Welt noch nicht.
- Teleport im Spiel (`!teleport coordinates X Y Z Welt`) geht in der Entwicklungsumgebung mit jedem Account
  (`gm_commands_for_all` in Bezgelors `config/dev.exs`). Ein öffentlicher Server verlangt dafür eine Rolle.
