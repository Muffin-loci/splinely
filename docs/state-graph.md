# Visual state graph

Open the **Zustände** (States) tab. Pick a machine at the top, or create one with **+ Neue Maschine**;
**Umbenennen** and **Löschen …** (with a confirmation in the editor) sit next to the picker. Every machine
has its own graph.

## The graph

- The graph fills the tab (at least 420 px high). Drag empty space or use the middle mouse button to pan,
  zoom with the mouse wheel or a pinch (around the pointer), **−**/**+** zoom in steps, **Alles zeigen**
  fits every state, **Automatisch anordnen** lays states out from the start state, left to right.
- Each state is a box with its name and a short summary ("2 Änderungen · 1 Aktionen"). The start state
  is marked ▶ with a green border; while the preview runs, the current state glows ("jetzt aktiv").
- Arrows are curved and labelled in plain language, built from the transition: trigger ("bei Klick",
  "wenn die Maus drauf kommt", "nach 2 s", "bei „mein-ereignis“", "… auf „Knopf“"), guard ("wenn punkte ≥ 3",
  "wenn nicht offen") and crossfade ("· 0,2 s Überblendung"). Parallel and opposite arrows get separate
  lanes; self-transitions are loops above the box.
- Transitions from any state (`from: "*"`) start at a dashed **von jedem Zustand** box.
  **+ Übergang von jedem Zustand** shows it and starts such a transition.
- Hovering explains the item under the pointer in the line below the graph.

## Editing

- **Add a state**: **+ Zustand**, a double-click on empty space or **Neuer Zustand hier** in the right-click
  menu. A name field opens right away.
- **Rename**: double-click a state, press F2 or use **Umbenennen**. Typed names become valid ids (umlauts
  become ae/oe/ue/ss, spaces `_`); the hint shows what will be saved. Transitions, the start state, the
  stored position and mouse followers waiting for that state are updated.
- **Connect**: drag from the dot on the right of a state onto another state (or the same one for a loop),
  or choose **Übergang von hier** and click the target. Esc cancels.
- **Right-click** a state: Umbenennen, Als Start setzen, Übergang von hier, Was dieser Zustand tut …,
  Löschen …. Right-click an arrow: Bearbeiten, Übergang löschen.
- **Delete**: a state asks first and also removes its transitions (the last state cannot be deleted);
  arrows are deleted directly. Undo (Ctrl+Z) brings everything back.
- **Keyboard** (click the graph first): Tab / Shift+Tab select states, arrow keys move the selected state
  (Shift: further) or pan, Enter opens its card, F2 renames, Delete deletes, Esc cancels or deselects.
- Changes apply as soon as they are valid; every gesture is one undo step. If something is not valid yet
  (for example an empty event name), a message says why and **Änderung verwerfen** goes back.

## Details panel

- **Was dieser Zustand tut**: which forms change while the state is active (form names, only properties
  the form has, values start from the form's current value), actions on entry and exit, and an optional
  screen-reader announcement. **Wege von hier** lists the outgoing transitions.
- **Transition card**: from (including "von jedem Zustand") and to, "Bei einem Ereignis" (event list with
  plain names, own names, target form or clip) or "Nach einer Wartezeit", a condition ("Nur wenn …":
  variable, =, >, ≥, <, ≤ and value), crossfade, actions and the order in which transitions are checked
  (the first matching transition wins).
- **Variablen**: a table with name, kind (Ja/Nein, Zahl, Text) and start value. Renaming updates guards,
  "Variable setzen" actions, parameter clips, blend spaces and blend trees; a variable that is still used
  cannot be deleted. Changing the kind resets conditions and actions on it to the new kind's default.
- **Vorschau testen**, the guided assistant, mouse followers and behavior scripts follow below.

## JSON for experts

The raw machine and variable JSON is collapsed under **Für Profis: JSON**. When the JSON draft differs from
the project, the tab says so; the graph keeps working and shows the project. **JSON-Entwurf übernehmen**
lets the draft win, **JSON-Entwurf verwerfen** reloads it from the project.

## Stored layout

Graph positions are saved per machine in the optional `layout` field (`state id` or `"*"` → `[x, y]`),
omitted while empty and written once a state is moved or arranged. Both runtimes ignore it; Splinely 0.7
and older refuse files that contain it. The state machine itself is shared by editor preview, native
runtime and browser runtime. Custom JavaScript is not executed by these graph controls. See
[isolated preview](isolated-preview.md) for a separate browser-only workflow for untrusted project scripts.
