# Verhaltensskripte (`project.behaviors`)

Kleine Regeln, die **gleich** im Browser (`runtime/src/splinely.js`), in der nativen Runtime (`splinely_runtime`, auch `splinely-viewer --runtime rust`) und in der Editor-Vorschau laufen – dort als Bevy-System (`splinely_editor::behavior_ecs`). Quelle: `crates/splinely_document/src/script.rs` (Lexer, Parser, Interpreter); der Browser hat einen Zwilling derselben Grammatik. Gemeinsame Fälle: `runtime/tests/fixtures/behaviors.cases.json`, erwartete Ergebnisse erzeugt der Rust-Kern (`behaviors.expected.json`), Node-, Runtime- und Editor-Tests prüfen dagegen.

```text
on start { set speed = 0; }
on frame when speed < 1 { set speed = min(1, speed + dt * 0.5); }
on click(button) { play wave; fade walk to 0 over 0.3; emit greet; }
on "clip.end"(wave) { prop hand.rotation = 0; sound hello; }
```

- **Regeln:** `on start`, `on frame`, `on EVENT` oder `on EVENT(ZIEL)` (Ereignisnamen wie bei Zustandsmaschinen, auch `"clip.end"`), optional `when AUSDRUCK`, dann ein Block.
- **Anweisungen** erzeugen normale Aktionen: `set VAR = A;` (setVariable, Variable muss als Zahl/Boolean/Text deklariert sein), `play CLIP;`, `stop CLIP;`, `fade CLIP to A [over A];` (blendClip, Gewicht auf 0..1 geklemmt), `emit EREIGNIS[(ZIEL)];`, `prop KNOTEN.EIGENSCHAFT = A;` (setProperty, nur Zahleneigenschaften; Deckkraft geklemmt, Größen ≥ 0), `sound ASSET;` (playAudio), `if A { … } else { … }` (auch `else if`).
- **Ausdrücke:** Zahlen, `true/false`, Texte ohne Escape (≤ 256 Byte), Variablen, `dt`, `time` (Sekunden seit Start), `pointerX`, `pointerY`, `pointerInside`, `state(maschine)`; `+ - * / %` (Division durch 0 ergibt 0), Vergleiche, `&& || !`; Funktionen `min max clamp lerp abs floor ceil round sqrt sin cos sign` (Winkel in Grad).
- **Prüfung** beim Laden (`validate`, Browser-`normalize`): Syntax, Clips, Assets, Variablen, Knoten/Eigenschaften müssen existieren. Laufzeitfehler (z. B. Text statt Zahl) beenden nur den aktuellen Lauf und werden gemeldet (Browser: `diagnostics`, nativ: Host-Aktion `diagnostic`).

## Sicherheitsmodell und Grenzen

Die Sprache ist **total**: keine Schleifen, keine Rekursion, keine Funktionen definierbar, keine Objekte. Ein Lauf kann höchstens so viele Schritte machen, wie das Skript Knoten hat. Zusätzlich: ≤ 10 000 Schritte je Lauf, ≤ 100 000 Schritte je Bild für alle Skripte (darüber wird das Skript abgeschaltet und gemeldet), ≤ 1 000 Aktionen je Lauf, Syntaxbaum-Tiefe ≤ 128 (Parser und Auswertung rekursieren nie tiefer), ≤ 10 000 Knoten und ≤ 64 KiB Quelltext je Skript, ≤ 256 Skripte. Es gibt **keinen** Zugriff auf Netzwerk, Dateien, DOM, Zeitgeber oder andere APIs – nur auf die oben genannten Runtime-Fähigkeiten, die dieselben Prüfungen wie Zustandsaktionen durchlaufen. Speicher ist durch die Größe des Syntaxbaums und die Textlänge begrenzt. `on frame`-Regeln halten die Bildschleife des Browsers wach (kein Idle-Schlaf) und schalten die Web-Animations-Auslagerung ab.

## Warum keine eingebettete JavaScript-Engine für `customJs`

Geprüft wurde, `customJs` im nativen Viewer/Canvas mit einer reinen Rust-JS-Engine (Boa) in einer Sandbox auszuführen. Entscheidung: **nicht umgesetzt**, stattdessen diese Sprache.

- Offline-Build: Weder Boa noch eine andere JS-Engine ist im Abhängigkeits-Cache dieses Projekts vorhanden; QuickJS-Bindungen (rquickjs) wären C-Code, also nicht „rein Rust“.
- Speichergrenzen: Boa bietet Schleifen-/Rekursionsgrenzen, aber keine harte Heap-Grenze. Ein feindliches Skript (`'x'.repeat(1e9)`, große Arrays) könnte den Editor-Prozess trotz Zeitlimit zum Absturz bringen. Eine verlässliche Grenze bräuchte einen separaten Prozess mit OS-Limits.
- Kompatibilität: `customJs` ist für die Browser-API geschrieben (`splinely.on`, `audio.unlock`, DOM, Promises). Eine native Engine müsste große Teile davon nachbauen; halbe Kompatibilität wäre verwirrender als keine.
- Angriffsfläche: eine ganze JS-Engine in einem Programm, das fremde Dateien öffnet, ist viel Code mit eigenen Fehlern; diese Sprache hat wenige hundert Zeilen je Laufzeit, die vollständig getestet sind.

`customJs` bleibt deshalb Browser-only und läuft nur nach ausdrücklicher Freigabe (`--trusted-js`); die native Runtime und `--runtime rust` führen es nie aus, Verhaltensskripte dagegen schon.

## Bevy-Systeme → Browsercode: begrenzter Weg

Beliebige Bevy-Systeme werden **nicht** übersetzt (Rust-Code mit Abfragen, Ressourcen und Seiteneffekten lässt sich nicht sicher und allgemein in Browsercode übersetzen). Der unterstützte Weg ist diese Sprache: `BehaviorHost::new(&project)` übersetzt die Skripte eines Projekts in Programme, die ein echtes Bevy-System (`behavior_system`, eigene `World` und `Schedule`) pro Bild/Ereignis ausführt; die Browser-Runtime interpretiert dieselben Programme. Was ein Bevy-Plugin dem Browser mitgeben will, muss als Verhaltensskript (oder als deklarative Zustandsmaschine/Mischbaum) formuliert werden. Umfang: Variablen, Clips, Ereignisse, Zahlen-Eigenschaften, Audio-Cues – keine Entity-Erzeugung, keine Abfragen über beliebige Komponenten, keine eigenen Ressourcen.

## CLI

```sh
splinely-cli behavior set scene.sply --id faster --source 'on click(box) { set speed = min(1, speed + 0.25); }' --output scene.sply
splinely-cli behavior set scene.sply --id walk --source @walk.sbs --output scene.sply
splinely-cli behavior check 'on start { set x = 1; }'     # nur Syntax
splinely-cli behavior run scene.sply --id faster --trigger click:box   # Trockenlauf: Aktionen als JSON
splinely-cli behavior list scene.sply
splinely-cli behavior remove scene.sply --id faster --output scene.sply
```

Editor: Abschnitt **Verhaltensskripte** im Zustandsbereich (Fehler mit Zeile direkt unter dem Textfeld; „Übernehmen“ prüft das ganze Projekt). Die Vorschau führt `on start`, Ereignis- und `on frame`-Regeln aus.
