# Zonen im ParaWorld Editor

Öffne eine AREA oder eine gestreamte Karte und drücke **6**. Der Editor erkennt die Zone in der ausgewählten Zelle und durchsucht im Hintergrund die übrigen Kacheln der Karte. Bei einzeln geöffneten Dateien wie `Test.4040.area` gehören die gleichnamigen Kacheln im selben Ordner dazu.

| Reiter | Aufgabe |
| --- | --- |
| **Zones** | Zone auswählen, Subzone erstellen oder ganze Zellen zuweisen |
| **Paint** | Grenzen direkt auf dem Gelände malen und prüfen |
| **Sky** | Himmel auswählen, zuweisen und bei anderer Tageszeit ansehen |
| **Music** | Sound-Kit der ausgewählten Zone ändern |
| **More** | Zoneninhalte, Orte, Regionen und Minimap bearbeiten |

### Zone auswählen

**This map** zeigt die verwendeten Zonen und ihre übergeordneten Einträge. **Tile** beschränkt die Auswahl auf die aktuelle Kachel. Über **All** kannst du eine Zone wählen, die auf der Karte noch nicht vorkommt. Die Suche gilt für die gewählte Ansicht.

Für eine Subzone wähle die Hauptzone, öffne **Create zone or subzone** und aktiviere **Child of selected zone**. **Create** schreibt die neue Zone und ihren Namen direkt in den Spielordner. Die neue Zone ist sofort ausgewählt.

### Grenzen malen

Wähle **Paint on terrain** oder öffne **Paint**. Die türkis hervorgehobene Fläche gehört zur ausgewählten Zone. Die Farben werden nach dem Loslassen aktualisiert. **Show zone colours** schaltet die Ansicht um.

| Bedienung | Wirkung |
| --- | --- |
| Linke Maustaste ziehen | Ausgewählte Zone malen |
| Umschalt oder Strg beim Ziehen, alternativ **Erase** | Grundzone aus Platz 0 wiederherstellen |
| Alt + Linksklick | Zone unter dem Mauszeiger übernehmen |
| Plus / Minus oder Alt + rechte Maustaste horizontal ziehen | Pinselradius zwischen 0,5 und 64 Metern ändern |
| Strg+Z / Strg+Y | Pinselstrich rückgängig machen oder wiederholen |
| Strg+S | AREA-Änderungen speichern |

Jede 32-Meter-Zelle hat vier Zonenplätze und 64 × 64 Abtastpunkte. Lege auf einer leeren Karte zuerst die Grundzone über **Zones → Assign whole cells → Zone only** fest. Male anschließend die Subzonen. Die gelbe Markierung in der Zellkarte zeigt den Bereich für die Zuweisung ganzer Zellen. Diese Zuweisung ersetzt auch fein gemalte Grenzen innerhalb der betroffenen Zellen.

### Himmel und Musik

**Sky** zeigt zuerst die verwendeten Skyboxen. Über **All skies** findest du weitere. **Apply sky to matching cells** aktualisiert nur ganze Zellen der gewählten Zone. **Include subzones** bezieht Unterzonen ein. Zellen mit weiteren Zonen bleiben erhalten. Im Streaming-Modus erweitert **Across all currently loaded tiles** die Änderung auf die gerade geladenen Kacheln. Unter **Assign whole cells** kannst du den Himmel gezielt für einzelne Zellen setzen.

Unter **Music** wählst du ein Sound-Kit nach Quellzone oder ID. **Copy parent** kopiert das aktuelle Kit der Hauptzone einmalig. **Original** wählt den ausgelieferten Wert, **No own kit** setzt die ID auf 0. **Save kit** schreibt sofort in die WorldZone.tbl des Spielordners. Das gilt überall für diese Zonen-ID. Andere Zonen und Subzonen behalten ihre eigenen Einträge.

Der Editor bearbeitet Clientdaten. Serverdateien im Format .nfmap bleiben unverändert.
