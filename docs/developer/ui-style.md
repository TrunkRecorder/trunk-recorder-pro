# Interface style

How the browser interface (`web/`) looks and is organized, so new screens fit
in. It covers the design tokens, type, layout patterns, components and the
way the interface talks. The styles are in `web/src/styles.css`; the setup
page's building blocks are in `web/src/SetupLayout.tsx`; the dashboard's are
in `web/src/charts.tsx`.

The interface has three kinds of screen, each with its own density:

| Kind | Where | What it's for | Density |
| --- | --- | --- | --- |
| **Dashboard** | Overview, Listen, RF, Decode, Radio system, Platform, Plugins, Interfaces | Watching the recorder: figures, charts, status | Dense; figures are the largest type |
| **Setup** | Setup (its tabs, in three groups: Capture: Systems, Radios; Recordings: Recording, Data; Connections: Access, Plugins, Interfaces) | Changing settings | Roomy; headings and labels lead |
| **Guide** | The setup guide (`Onboarding.tsx`, `.ob-*`) | One question at a time, for someone new | Large type, line art, one column |

Pick the one a new screen is closest to and follow its rules; don't mix them
on one page.

## Principles

1. **Group by what someone is trying to do, not by how the config is
   stored.** A system's "On the air" group holds its control channels and
   its band plan because both answer "where is it?", though they are
   different keys.
2. **Every level of the hierarchy looks different.** A reader should be able
   to tell a section from a card from a group from a field by size and
   weight alone, without reading.
3. **Say what a thing is for, once, where it is.** A section and a group
   each get one line on their purpose. A field's hint says what to enter or
   what changes; it doesn't repeat the label.
4. **Status is shown, not hidden.** A folded card still shows whether it's
   recording and whether it's covered. A problem says why, next to where to
   fix it.
5. **Nothing moves under the pointer.** Folding, adding and removing keep
   the other cards as they were.
6. **Infographic, not prose.** Someone should understand a screen by
   looking, not reading:
   - **Data is never inside a sentence.** A number, count, frequency or
     state goes in its own element (`Stat`, `Fig`, `Figs`, a chip, a meter)
     with a short label beside or above it: "Calls **326,944**", not "…the
     call index. 326,944 calls". Make it stand out by size, weight or
     status colour.
   - **Labels are a few words.** A label or chip is 1–3 words; a hint is at
     most one short line (≈8 words, no full stop needed); a group's or
     section's line is one short phrase, or none when its name says it.
     Drop what the control already shows (a unit in the label, "Optional",
     "Default 75 kHz" next to a field showing 75).
   - **If it takes a paragraph, change the control.** A setting that needs
     explaining gets a clearer name, a picture (a band, a meter, a preview
     of the result) or better choices (a segmented control naming the
     outcomes) before it gets more words. What still needs a why goes in an
     `<Info>` (shown on hover), never as always-visible text.
   - **Repeat nothing.** A hint never restates its label; text shared by
     several cards is said once, above them.

## Tokens

All colours are CSS custom properties on `:root`, with a light set under
`@media (prefers-color-scheme: light)`. Use the tokens, never literal
colours, so both themes keep working.

| Token | Use |
| --- | --- |
| `--bg` | The page; inputs inside cards (a field is a well, darker than its card) |
| `--panel` | Cards and panels |
| `--panel-2` | Raised things inside a panel: a hovered row, a dashboard tile's well |
| `--line` | Every border and rule |
| `--text` | Text |
| `--muted` | Hints, secondary text, inactive tabs, icons at rest |
| `--accent` | The one action colour: the selected tab, the primary button, focus rings, links, a switch that's on |
| `--ok` / `--warn` / `--bad` | Status only (lights, chips, banners, `.why`), never decoration |
| `--rec` | Recording, live audio |
| `--sys-0` … `--sys-5` | A system's own colour (`systemColor()`), used the same everywhere it appears |
| `--series-*`, `--seq-*`, `--hot-*` | Chart marks only; see the comment above them in `styles.css` |

Tints are made with `color-mix(in srgb, <token> N%, transparent)`, typically
13–16 % for a chip or pill background, so they follow the theme.

Radii: 6–8 px for inputs and small buttons, 10 px for wells and details
boxes, 12–14 px for cards, 999 px for pills and chips. Fonts: the system UI
font; `--mono` for frequencies, IDs, paths, codes and anything typed that
must be read exactly.

## Type

### Setup

Set on `.setup` as custom properties. Each level is a step down in **both**
size and weight, so the order holds even at a glance:

| Level | Token | Size / weight | Colour | Element |
| --- | --- | --- | --- | --- |
| Page | (topbar) | 22 px / 600 | `--text` | `h1` in the top bar |
| Section | `--fs-section` | 24 px / 650, −0.015em | `--text` | `.set-section-head h2` |
| Card | `--fs-card` | 18 px / 650 | `--text` | `.set-card-title h3`, `.panel-head h2` |
| Group | `--fs-group` | 16 px / 650 | `--text` | `.set-group-head h4` |
| Field label | `--fs-label` | 14 px / 550 | `--text-2` (text softened toward muted) | `.field-label` |
| Body, inputs | — | 15 px / 400 (the dashboard's body is 14 px) | `--text` | |
| Hint | `--fs-hint` | 13.5 px / 400 | `--muted` | `.field-hint`, group and card sub-lines |

A section's description is 14 px muted, and a card's sub-line is 13 px muted.

Rules:

- Headings are sentence case ("Talkgroups and units"), never all capitals.
- A field label is never larger or bolder than its group's heading.
- Don't add a size between these steps. If something needs to stand out,
  it's probably a level of its own (a group, a card) or a chip.

### Dashboard

Numbers lead, and each level of heading is a step down in size, as in
Setup. The tokens are on `:root`, so Setup's chips and asides use them too:

| Level | Size / weight | Colour | Element |
| --- | --- | --- | --- |
| Page | 22 px / 600 | `--text` | `h1` in the top bar |
| Section | `--fs-heading` (18 px) / 650 | `--text` | `h2.section-title` ("Systems", "Over time") |
| Card or panel | `--fs-panel` (15 px) / 600 | `--text` | `.card-title h3`, a panel's `h2` |
| Figure | `--fs-hero` (2.6 rem), `--fs-kpi` (1.65 rem) / 650 | `--text` | `.stat-value` |
| Figure's label | `--fs-caption` (12 px) / 550, capitals | `--muted` | `.stat-label` |
| Table heading | `--fs-caption` (12 px) / 550 | `--muted` | `table.calls th` |
| Body, table cells | `--fs-body` (14 px), `--fs-small` (13 px) | `--text` | |
| Hint, sub-line | `--fs-small` (13 px) | `--muted` | `.hint`, `.stat-sub` |
| Smallest (axes, badges) | `--fs-tiny` (11 px) | `--muted` | `.axis`, `.badge-kind` |

- Headings are sentence case. Capitals are only for a figure's label, which
  sits right above its number.
- A new rule names its size by token, never in px: one token, one meaning.
- Nothing is smaller than 11 px, and sizes are whole steps: 11, 12, 13, 14,
  15, then the headings.
- A count beside a heading is a `.count` badge ("Active calls `4`"), never
  "(4)" or part of the name.
- A figure's level is `levelOf(value, zone)`, its zone from `ZONES` (`web/src/dash/data.ts`), whose lines are the
  recorder's (`problems.rs`): never two numbers in the page.
- Colour says what kind of thing text is: `--text` for names and values,
  `--muted` for labels, units and hints, a status colour only for a status,
  `--mono` for what's read exactly (frequencies, IDs).

`h2.big` (26 px) is for the page's one message when there's nothing to
show ("Not recording").

### Guide

17 px body, 28–38 px titles (`.ob-title`), 19 px lead, 15 px hints. It's
read once, slowly, by someone new.

## Setup's layout: section → card → group → field

```
Section   "Systems"   P25, SmartNet … control channels.   [Expand all] [Add a system ▾]
┌ Card ─────────────────────────────────────────────────────────────────────────┐
│ ›  ● wmata   SmartNet / SmartZone   [CC → 1, 2]   ◉ Record  Remove │
├────────────────────────────────────────────────────────────────────────────────┤
│ Basics                 │ Short name            Name                            │
│                        │ [wmata          ]     [                ]              │
│                        │ Type                  Modulation                      │
├────────────────────────┼───────────────────────────────────────────────────────┤
│ On the air             │ Control channels, MHz                                 │
│                        │ [496.43750, 490.86250 …                             ] │
└────────────────────────┴───────────────────────────────────────────────────────┘
```

### Section (`<Section>`)

A heading for one kind of thing on a tab, a one-line description, and the
actions for the whole list on the right: the primary one (Add …) last, as a
plain `.btn`; others (`Import …`, `Expand all`) as `.btn.ghost` before it.
The section's cards follow, 16 px apart. Sections are 36 px apart.

One button can hold several choices: `<MenuButton>` ("Add a system": Trunked, Conventional, Import…). An empty list shows `.set-empty`: a dashed box saying what's missing and
what to do ("No trunked systems yet. Add one, import a Trunk Recorder
config, or find one on the air below.").

### Card (`<Card>`, or a plain `section.set-card`)

One thing: a system, a radio, the log. Its head has:

- the name (`h3`) and, under it, a one-line summary in `.set-card-sub`
  (type, frequency, rate, "3 channels, 2 on"): enough to recognize it
  folded;
- status chips: what's right or wrong with it now ("CC → 1, 2", "Voice 14/14", "2 to finish");
- on the right, its controls: the on/off `<Switch>` ("Record"), then
  `Remove` as a small ghost button. Remove always confirms when it loses
  data, and says what stays ("Its recordings stay on disk").

A system's card has a 4 px left border in its system colour.
`className="off"` (not recording) dims the body but not the head, so the
switch stays clear.

**Folding.** Cards that repeat in a list (systems, conventional systems,
radios) use `<Card cardKey n>`, which folds to its head:

- The whole name area is the toggle button (a chevron that turns), with
  `aria-expanded`. The switch and buttons sit outside it.
- Open state is remembered per card in `localStorage` (`trp.setupCards`,
  by the card's `cardKey`: `sys:dcfd`, `src:0`).
- With one card in a list it starts open; with several, folded. Adding one
  calls `addCard()` so the new card opens and the others keep how they
  look; a card's open state is keyed by its `cardKey`, so the ones after a
  removed one keep theirs.
- A list of two or more gets `<ExpandAll>` in its section's actions.
- A folded card keeps its body rendered (`hidden`), so `showTodo()` can
  find a field inside, open the card (`data-card`, `data-collapsed`) and
  scroll to it. Anything that links to a setup field should go through
  `showTodo()`.

A card that's alone on its tab and short (Log, M4A) doesn't
fold: use a plain `section.set-card` with a `.set-card-head`.

### Fold (`<Fold>`, `SetupLayout.tsx`)

A part of a card that folds to its head with a chevron like a card's (a summary like "as Recording" or "3 changed"). `kind`
is `panel` (a box of its own: a copy of a plugin), `row` (a list with rules
between: a copy's systems) or `quiet` (what few change, folded at first:
System overrides).

### SubTabs (`<SubTabs>`)

A tab's halves (Settings | Install) on Setup's Plugins and Interfaces tabs.
Setup's own tabs are in three labelled groups (Capture, Recordings, Connections).

### Group (`<Group>`)

Settings that answer one question, under a short noun-phrase title
("Storage", "Gain", "Where it goes") and an optional one-sentence hint. On a
wide card the title and hint take a 200 px column on the left and the
fields fill the right; below about 760 px of card width (a container
query) they stack. Groups in a card are separated by a 1 px rule.

- `cols={2}` (the default) or `cols={3}` lays fields in columns; `cols={1}`
  when each field needs the width (a list of plugin settings, an override
  panel).
- Inside a group, checkboxes (`<Toggle>`), `.wide` fields, `details.help`,
  banners and paragraphs always take a whole row. So: short inputs side by
  side, and toggles as a list beneath them.
- `full` puts the title above and lets the body use the card's whole width,
  for a table (a conventional system's channels). Its `actions` (Import,
  Export, Add a channel) go on the right of the title.
- `fold={{ key, open, summary }}` makes a group that can grow long (a list
  that comes from a lookup, like FCC licenses) fold to its title, with a
  chevron like a card's. `key` remembers it per browser, as cards are;
  `open` is how it starts (open while short); `summary` replaces the body
  while folded ("20 frequencies, 5 call signs: …"). Settings someone must
  see never fold.
- 2–6 fields make a good group. More than that is usually two groups; one
  field on its own usually belongs in a neighbour (unless it's the only
  thing of its kind, like "Units").
- Order groups from what everyone sets to what few touch: Basics first,
  overrides (Plugins, Recording) or Advanced last.

Group names used so far, to reuse where they fit: **Basics** (names, type),
**On the air** (where to find it), **Talkgroups and units**, **Sites**,
**Call path** (a system's radio → recorded → sent-to steps, each a link to
where it is set; its signals under it) and **Call rules** (a system's own
versions of what the Recording tab sets, in two folds, **Recording** for call
rules and **Archive** for file names and what's kept; a rule left alone says
"from Recording", one set here has a blue dot),
**Device**, **Tuning**, **Gain**, **Frequency correction**, **Storage**,
**Recording**, **Startup**, **Mac app**, **Where it goes**, **What it
says**.

### Field (`<Field>`)

A label, the input, and an optional hint below. Its `origin` says where the
value is from: "from <copy name>" beside the label for a field left empty that
the copy sets, a dot for one set here or changed from its default.

A number with a known range is a `<SliderNumber>`: a slider with its box
beside it. Use it for gain, squelch, pre-roll and the call rules' numbers; a
level with no box to type in ("+3") is a slider alone.

- **Label:** the thing, in sentence case, with its unit after a comma in the code:
  "Gain, dB", "Center frequency, MHz", "Pre-roll, s". No colon. `unitOf` reads
  the trailing unit and `LabelText` leaves it out of the label, so Setup shows
  the unit inside the number's box ("Pre-roll" with "s" in it).
- **Hint:** short, no closing full stop, starts with a capital. Says the
  range, the default, the consequence or an example ("0–49.6", "Later ones are fallbacks", "Top outbound channel"). A hint that
  isn't needed is left out. When a field is overridden, the hint says the
  default ("Default: 3").
- **Placeholder:** what happens when empty ("any", "auto", "from the
  air", "Default (keep all)"), or an example ("154.430, 155.100").
- Frequencies, IDs, paths and codes use `.mono`.
- `needs` / `anchor` mark a field an import left to fill in (`.needs`, a
  warning ring); the to-do list's Show scrolls to it.

### Inputs (`inputs.tsx`, `fieldText.ts`)

Every setting typed in is a `<DraftInput>`: plain text a `<TextInput>` or
`<TextArea>`, a number a `<NumberInput>` (`hex`, `gain`, `narrow`), anything
else (frequencies, a list, a channel table, minutes) a `<DraftInput>` with a
codec from `fieldText.ts`. Never a bare `<input onChange>` that writes the
config. While focused it keeps the text as typed. It passes the value on,
parsed, once: when the field is left or Enter pressed (a `<TextArea>`:
Ctrl/⌘+Enter), or when its page goes away. Escape puts it back. Left, it
shows the value kept. Each value passed on is a save, and can restart a
plugin or rename a system and its files, so it's one per word typed, not one
per letter. So:

- Switches, menus and buttons act at once: each is one deliberate action.
- A text input that isn't a setting (a search, a filter, a form submitted
  with a button) can stay a plain `<input>` with its own state.

- Clamp, round or default in the `onChange`, never in the input: a squelch
  of 12 is typed "1" first, -5 is typed "-" first, and the field must not
  snap back while that happens.
- A new kind of text is a new codec in `fieldText.ts`, with a test in
  `fieldText.test.ts` (`npm test`), not a new input component.
- A hidden file input is `<FileInput>`: it clears after each pick, so the
  same file chosen again is read again.
- A short name is cleaned with `cleanShortName`.

### Toggle (`<Toggle>`)

A checkbox with the label, and the hint on its own line beneath (first
letter capitalized by CSS). Use it for settings. Use the `<Switch>` (a
sliding switch) only for the one on/off that decides whether a whole card
does anything (Record, a plugin's On).

When a toggle can't do anything with the current settings, disable it and
say why in its hint ("Both are kept anyway").

### Disclosure (`details.help`)

For what most people never open: help text ("CSV format", "Dongle not
showing up?"), and advanced or override panels. The summary says what's
inside and its state: "Site lock — off", "Archive — 3
changed" ("Archive — as Recording").

### Find a setting and how changes stand

The search at Setup's top right (`web/src/SetupSearch.tsx`) reads the pages
themselves, so a new field needs nothing registered: give it a clear label.
Beside it Setup says how changes stand: **Saved** (**Saved · live**),
**N not applied**, **Restart to apply**, **Next app start**.

### Needs setup

**Needs setup** is the one phrase for "not set up yet" (a plugin, a system's
plugin section, a TETRA speech codec). Don't use "Not set up".

## Dashboard patterns

- **Page:** `.page`, a column 20 px apart; sections headed by
  `h2.section-title` over a `.card-grid` (cards at least 320 px wide).
- **Card** (`Card` in `charts.tsx`): a title (a link to its page when there
  is one), an optional status light (`level`: ok / warn / bad / idle) and,
  when not ok, a `.why` line saying why, in words. `detail` adds "More ▾".
- **Drilling down** (a system on Decode or Radio, a source on RF, a
  talkgroup or radio): the page starts with `BackBar` (`charts.tsx`),
  "← All systems", "← All sources" or "← <system>", with what picks within
  the page beside it (Decode's sites, Radio's systems). Never a button off
  on the right of a header.
- **Figures** (`Stat`): an uppercase label, the value large, the unit
  small and muted beside it, then a sub-line or sparkline. A warning shows
  as a coloured inset line on top of the tile, not a coloured value.
- **Status lights** (`Light`) are the same in the side rail, on cards and
  in rows: green ok, amber warn, red bad (pulsing), grey idle. A light
  always has a title saying why.
- Chart rules (colour order, ramps, empty states) are in the comment above
  the `--series-*` tokens in `styles.css`.

## Shared components

| Component | Class | Notes |
| --- | --- | --- |
| Button | `.btn` | `.primary` for the one main action on the screen (Start); `.ghost` for secondary; `.small` in rows and card heads; `.danger` text for destructive |
| Icon button | `.icon-button` (`<IconButton>`, `SetupLayout.tsx`) | A table row's actions, in the row's first column (`td.row-icons`) so a long row can't push them out of sight. Muted until pointed at; the label shows beside it on hover or focus, and is its `aria-label` |
| Chip | `.chip` | A short status or fact; `.ok` / `.warn` / `.bad` tint it. Two or three words ("CC → 3", "Voice 14/14") |
| Pill | `.pill` | The recorder's state in the top bar |
| Banner | `.banner` | A message across a page or card; `.bad` for errors; `.subtle` for a reminder. Has its action on the right ("Open setup", "Dismiss") |
| Segmented choice | `.seg` | A choice among 2–5 that changes what else is shown (a radio's kind); the chosen one filled with `--accent` |
| Tabs | `.setup-tabs` | Text and icon on a rule, the current one underlined in `--accent`; a count and a to-do badge after the name |
| Table | `<TableWrap>` (`scrollRow.tsx`) | Put a table in one: it scrolls sideways by itself, and fades out at an end with more past it. A list that can grow long gets `className="tall"`, so it scrolls in its box under its headings, with both scroll bars in reach. Under tabs, give it the tab as its `key`, so each list starts at its top |
| Live table | `<LiveTable>` (`scrollRow.tsx`) | A table whose rows come and go while it's watched (calls, open channels), with something under it: a `<TableWrap>` in a box of one height, so the page under it stays put. Give it what to say when it's `empty`, and a `note` for a line that comes and goes with the rows. `tall` for the list the page is opened for. A row of chips that comes and goes needs the same: keep its line (`OnAirChips`, `dash/Calls.tsx`) |
| Sorted table | `useSortedRows`, `<SortHead>` (`sortTable.tsx`) | Headings that sort: a click sorts by the column, another turns it round. Say what each column sorts by, one thing a column, and `first: "down"` where the most or the latest is wanted first. A column can have no heading: something else picks it (Talkgroups' Sort buttons). Rows that change while they're shown don't move under the pointer |
| Select | `select` | Every `<select>` gets `appearance: none` and the interface's own arrow from one rule in `styles.css`, so menus look the same in Safari. Don't restyle a select's `background-image` |
| Empty state | `.set-empty`, `.empty`, `.chart-empty` | Says what's missing and what to do |

## Writing

- Plain words, sentence case, short. Say what something does for the
  person, not how it's implemented ("RAM spool", not "Enable tmpfs spool").
- Trunk Recorder's own names for settings are kept where people will look
  for them, or given in a hint, so a config can be brought over.
- Name buttons with a verb and object: "Add a system", "Import CSV…",
  "Use this file". An ellipsis means a dialog or picker follows.
- Numbers keep their unit; ranges use an en dash ("0–49.6").
- Errors and warnings say what's wrong and what to do, where it can be
  done.

## Responsiveness and accessibility

- Every screen works down to phone width: the rail turns into a top bar
  under 900 px; groups stack when their card is narrow (container queries
  on `.set-card`); grids drop to one column under 540 px.
- Every interactive element is a real `button`, `input`, `select` or
  `summary` with a visible focus ring (`--accent`). A toggle that shows or
  hides something has `aria-expanded`; tabs use `role="tab"` and
  `aria-selected`.
- Motion is short (≤ 0.15 s) and off under `prefers-reduced-motion`.
- Colour is never the only signal: lights have titles, chips have words,
  invalid inputs have a message.
- Anything kept in `localStorage` (tabs, folded cards) is a convenience,
  wrapped in `try`/`catch`; the page works without it.
