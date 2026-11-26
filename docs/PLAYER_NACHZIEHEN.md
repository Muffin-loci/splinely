# Players nachziehen (Splinely 0.7)

Stand 26.11.2026, Branch `luecken`. Was die beiden anderen Player brauchen, damit Dateien mit den neuen Feldern
laufen. Bis dahin erzeugt Spry mit `--ziel alt` (Standard) Dateien ohne diese Felder; die laufen überall.

| Feature (0.7) | Lociera-App (`oberflaeche/sply/sply.js` + `splinely-0.5.5.js`) | Studio (`renderer/module/sply_ablauf.js`, `figuren_neu/treiber/sply_figur.js`) |
|---|---|---|
| `from: "*"` | läuft schon (0.5.5 nimmt `'*'`), schließt aber den Zielzustand nicht aus → Zustand wird neu betreten. Klein: Laufzeit auf 0.7 tauschen (`splinely-0.7.0.js`) | `passt()`: `'*'` geht schon; `tr.to !== S.zust[sm.id]` ergänzen (1 Zeile) |
| Vergleichs-Wächter `gt/gte/lt/lte` | fehlt (`guard()` prüft nur `equals`). Mit Laufzeit-Tausch erledigt | `passt()` und `naechstes()`: `gleich(...)` durch eine `haelt(guard, wert)`-Funktion ersetzen (~10 Zeilen) |
| `variable.change` | 0.5.5 sendet es bei `variable(id).set()` – ok | **fehlt**: Key `eingabe` setzt nur `S.vars`. Nach dem Setzen `senden('variable.change')` aufrufen (2 Zeilen). Ohne das reagieren auch die `alt`-Zahlenautomaten (`bind_*`) nicht auf `eingabe` |
| `clip.parameter` (Parameter-Clip + Feder) | fehlt; Strict-Loader lehnt das Feld ab. Laufzeit-Tausch nötig (0.7 hat Federn, Wach-Halten, kein WAAPI-Offload) | neu: in `bewerte()` alle Clips mit `parameter` nach den normalen Clips abtasten bei `duration * clamp((p-min)/(max-min))`; `p` deterministisch aus den `eingabe`-Keys: Feder geschlossen auswerten (Formel BLENDING_SPEC.md) ab dem letzten Key, Startwert = Wert/Geschwindigkeit zu dem Zeitpunkt (rekursiv über die Keys) – ca. 40 Zeilen; `glatteVars` (linear) bleibt für alte Dateien |
| unterbrochene Überblendung (`prior`) | fehlt (springt bei Unterbrechung). Mit Laufzeit-Tausch erledigt | `betreten()`: statt `{von: alt}` die laufende Überblendung einfrieren (`{von, u, vorher}`), in `bewerte()` rekursiv mischen (~15 Zeilen). Selten sichtbar, weil Studio-Keys meist nach Ende der Blende kommen |
| Text als Umrisse (Spry `font`) | nichts nötig (Pfade) | nichts nötig (Pfade); Text-Knoten zeichnet das Studio sowieso in der Lociera-Schrift |
| `blendMode: additive` für `leerlauf/emo_*/akt_*` | läuft | läuft |
| Pfad-Overrides `d` in Zuständen (Balken, Torte in `alt`) | läuft (Mischen Zahl für Zahl) | läuft (`lerpWert` für `path`) |

Größe der Änderungen: Lociera-App = Laufzeitdatei tauschen (`splinely-0.5.5.js` → `splinely-0.7.0.js` aus
`~/.local/opt/splinely-luecken/`) und `ladeLaufzeit()`/`docs/SPLY.md` anpassen; `sply.js` selbst braucht nur
optional eine Methode `setzeWert(name, wert)` (`api.variable(name).set(wert)`). Studio = vier kleine Stellen in
`sply_ablauf.js`/`sply_figur.js` (oben), zusammen etwa 70 Zeilen, plus Tests in `test_treiber.mjs`.
