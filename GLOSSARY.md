# Glossary

One sense per term. Code, docs and prompts use these words.

## Language

### Calculations

**Calculation**: One text the user writes and keeps, stored as a plain `.txt` file named after its first **Line**.
_Avoid_: note, sheet

**Document**: The text of a **Calculation** as the engine evaluates it, top to bottom.

**Calculations folder**: The folder that holds every **Calculation**. Other devices may change it at any time.

**Calculations list**: The searchable list the user opens a **Calculation** from.
_Avoid_: sidebar, history

**Conflict copy**: The new **Calculation** that takes the user's edits when another device changed the file first.

### Lines

**Line**: One line of a **Document**. It has at most one **Result**.

**Result**: The value a **Line** calculates to, as shown beside it.
_Avoid_: answer, output

**Result column**: The column right of the text that shows each **Result**.
_Avoid_: result pane

**Header**: A **Line** that starts with `#`. It has no **Result** and ends a **Sum block**.

**Label**: The `Rent:` in front of a calculation, left out of it.

**Comment**: Text the user marks with `//` or quotes, left out of the calculation.

**Free text**: Words on a **Line** that mean nothing to the engine and are dropped without an error.

**Sum block**: The unbroken run of **Results** directly above a `sum` or `avg` **Line**.

**Grand total**: The running total of the **Results** in a **Document**, shown at the bottom of the window.
_Avoid_: sum

### What the engine knows

**Vocabulary**: The words of one language for units, currencies, operators and functions.

**Rates**: How many units of each currency or crypto coin one US dollar buys.

**Extension**: A `.js` file of the user's that adds variables, units or functions to the engine.
_Avoid_: plugin

### Numi

**Numi**: The Mac app, version 3.35, whose behaviour Numero copies.

**Oracle**: The results recorded from Numi's real engine, which Numero's must match.

**Deviation**: A deliberate difference from **Numi**.

### The app

**Preferences**: The window where the user changes how Numero looks and behaves.

**Menu-bar mode**: The mode in which Numero sits as an icon in the macOS menu bar or the Linux tray.
_Avoid_: tray mode

**Global shortcut**: The key combination that shows and hides the window from any app.
