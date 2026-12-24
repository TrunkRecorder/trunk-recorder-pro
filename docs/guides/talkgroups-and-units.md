# Talkgroups and units

This page explains how to give a trunked system its talkgroup names (from a CSV file or pasted
from RadioReference), how to choose which talkgroups are recorded, how to name radios, and how
talker aliases are learned over the air. The talkgroup and unit name keys are listed in the
[trunked systems reference](../configuration/systems.md).

## The talkgroup file

A trunked system works without a talkgroup file: every call is recorded and filed by talkgroup
number. With one, calls get names (the alpha tag, description and category go into the call JSON
and can be used in file names), and you can choose what to record.

Each system has its own, shared by all its sites. It's the **Talkgroups** field on the system card in **Setup** →
**Systems**:

- **Load CSV…** loads a Trunk Recorder talkgroup CSV.
- **Paste from RadioReference…** reads a talkgroup table copied from RadioReference's web page.
  See [Pasting from RadioReference](#pasting-from-radioreference).
- **Download** saves the system's talkgroup file as a CSV, `<shortName>.talkgroups.csv`.
- **Clear** removes it.

The talkgroup file isn't part of the config, and isn't kept as a path: Setup keeps a copy in the
recorder's store, and it stays with the system when you rename it. A `<shortName>.talkgroups.csv`
beside the config is read into the store at the first start,
and the file renamed `.imported` (`.unused` when the store already had talkgroups for that system). To change it later, edit your copy and load it
again, or **Download**, edit, and load, or edit one talkgroup on its page (below). Changes made while
recording take effect at once (the log says "Talkgroups updated").

When a file is loaded, chips under the field sum it up: where the names came from (when they came
more than one way, or some were edited by hand: "212 RadioReference", "3 edited"), how many talkgroups are **ignored** and
**encrypted**, and warnings for **no header row**, a missing column (`no Mode column`, or `no Mode
or Description column`; Trunk Recorder needs those, Trunk Recorder Pro doesn't), **unknown
column(s): …**, and rows without a number (`N no number`).

### Format

Trunk Recorder Pro reads Trunk Recorder's talkgroup CSV, in either of its forms.

**With a header row** (the first column is `Decimal`): the columns can be in any order, and only
`Decimal` is required.

```csv
Decimal,Hex,Alpha Tag,Mode,Description,Tag,Category,Priority
101,65,FD Disp,D,Fire Dispatch,Fire Dispatch,Fire,1
102,66,FD Tac 2,D,Fire Tactical 2,Fire-Tac,Fire,
203,cb,PD Tac,DE,Police Tactical,Law Tac,Police,
```

**Without a header** (Trunk Recorder's older form), the columns are fixed:
`Decimal,Hex,Mode,Alpha Tag,Description,Tag,Group[,Priority]`.

```csv
101,65,D,FD Disp,Fire Dispatch,Fire Dispatch,Fire
```

Either way:

- Fields are separated by commas, semicolons, tabs or `|`, whichever the first line uses (a
  spreadsheet set to a decimal-comma language saves with semicolons). A file loaded in Setup with
  anything but commas is rewritten with commas.
- Header names can be in any case. RadioReference's `DEC` and `Group` are read as `Decimal` and
  `Category`, and `AlphaTag` as `Alpha Tag`.
- Fields with a comma in them go in double quotes.
- Blank lines and lines starting with `#` are skipped, as is a spreadsheet's byte-order mark.
- A row whose `Decimal` isn't a number is skipped.
- A talkgroup listed twice takes its later row, in the first one's place.
- Columns not listed below are kept with the row and written back by **Download**, but aren't used.

### Columns

| Column | Used for |
|---|---|
| `Decimal` | the talkgroup number (required) |
| `Hex` | nothing (it's the same number) |
| `Alpha Tag` | the talkgroup's short name: shown everywhere, `talkgroup_tag` in the call JSON |
| `Description` | `talkgroup_description` in the call JSON |
| `Tag` | the service type ("Fire Dispatch"): `talkgroup_group_tag` in the call JSON |
| `Category` (or `Group`) | the group it belongs to: `talkgroup_group` in the call JSON |
| `Mode` | see [Mode](#mode) |
| `Priority` | only a negative priority (Trunk Recorder's `-1`) matters: it means ignore, as in Trunk Recorder. Default 1 |
| `Ignore` | `x`, `yes`, `y`, `true`, `1` or `ignore`: never record it. Trunk Recorder Pro's own column |
| `Preferred Site` | multi-site: the name of the site whose copy to keep (its **Site name** in Setup; a site without one goes by the system's short name) |
| `Preferred NAC` | multi-site: the same as Trunk Recorder writes it (a NAC, or RFSS and site as `RRRRssss`, in decimal) |

The multi-site columns are explained in
[Several systems and sites](multi-site.md#calls-heard-on-several-sites).

If you're coming from Trunk Recorder: `Priority` doesn't decide which calls get a recorder when
they run short; there is no such ranking.

### Mode

The `Mode` column uses RadioReference's letters. Two things depend on it:

| Mode | Effect |
|---|---|
| `E`, `DE`, `TE` | encrypted: not recorded (unless `recordEncrypted` is on); the call is still followed for its unit IDs and aliases |
| anything starting with `A` (`A`, `AE`, `Ae`) | analog: the call is recorded as analog FM, whatever the control channel says |
| `D`, `T`, `M`, `De`, `Te`, … | nothing special |

`De` and `Te` (encrypted only sometimes) are recorded. Analog only makes sense on a SmartNet
system with analog channels; see [SmartNet](smartnet.md#analog-and-digital-voice).

A conventional system has a talkgroup file of its own too, shown in Setup → **Systems**, on its card (as
**Talkgroup names**) once the system has a P25, DMR or NXDN channel. Those channels name the
talkgroups they hear by it; it isn't shared with a trunked system. See
[Conventional channels](conventional.md#talkgroup-names-on-digital-channels).

### Editing a talkgroup

On the **Radio system** page, open a talkgroup and click **Edit names** (**Name it** when it has none).
Its **Alpha tag**, **Description**, **Tag** and **Category** can be changed there, each saved as you
leave its box; **Tag** and **Category** offer the ones the system's talkgroups already use. A
talkgroup that isn't in the file gets a row. The lists stay read-only, so a stray click can't rename
anything. Calls from then on carry the new names, and so do plugins (MQTT, OpenMHz, transcription).

### Where names came from

Each talkgroup remembers where its names came from: the last change only, not a history. The
talkgroup's page says it under its heading ("Copied from RadioReference, 3 d ago", "Loaded from
dc.csv", "Edited by hand, 2 min ago"). It is one of:

| Origin | When |
|---|---|
| Loaded from *file* | **Load CSV…** (or a talkgroup file picked in the first-run guide) |
| Copied from RadioReference | **Paste from RadioReference…** |
| From the directory | a system imported from the systems directory |
| From Trunk Recorder's *file* | a Trunk Recorder config imported |
| Edited by hand | changed on the talkgroup's page |

Loading a file again only changes the origin of the talkgroups whose names it changes; the rest keep
theirs. Clicking **Ignore** doesn't change it: it isn't a name. If a file would replace names you
edited by hand, Setup asks first. The origin isn't written to a downloaded CSV (Trunk Recorder
would refuse the extra columns); **Setup** → **Data** exports it with the talkgroups.

## Choosing what to record

- **Ignore a talkgroup.** Put `x` in its `Ignore` column. Or, on the **Radio system** page, click
  **Ignore** next to the talkgroup; it becomes **Ignored ✕**, click again to record it again. That
  button edits the system's talkgroup file for you: it adds an `Ignore` column if there isn't one
  (and a header row to a file without one), and adds a row for a talkgroup that isn't in the file.
- **Only the talkgroups in the file.** Turn off **Unlisted talkgroups** under
  **Call rules** on the **Recording** tab (`recordUnknown`, on by default), or for one system under
  **Recording** on its card. This only has an effect once the system has a talkgroup file; with none,
  everything is recorded. A talkgroup that isn't in the file is still recorded while it's patched
  with one that is (a patch's supergroup usually isn't in anyone's file).
- **Every talkgroup, only some, or all but some, by number, range or pattern.** On a system's card,
  **Talkgroups recorded** picks them without a row for each: **All but these** `2????` skips every
  five-digit talkgroup from 20000 to 29999 (dynamic talkgroups that change daily), and keeps
  recording the rest, unlisted ones included. Type numbers (`101`), ranges (`1000-1099`) or patterns
  (`?` is one digit, `*` any number of digits), or pick from the system's talkgroups by number or
  name. Each entry shows its talkgroup's name, or how many of the file's talkgroups a range or
  pattern takes, and the line under it says how many of the file's are recorded. It's the same
  rule, and the same entries, as a plugin's **Talkgroups** setting, which picks what that plugin
  uploads. A talkgroup left out isn't recorded (**Not picked**), unless it's patched with one that
  is. The file's **Ignore** rows stay ignored, and **Unlisted talkgroups** still decides the
  talkgroups that aren't in the file. Saved as `recordTalkgroups`
  ([Systems](../configuration/systems.md#talkgroups-recorded-recordtalkgroups)), from the next start.
- **Encrypted talkgroups** aren't recorded; see the protocol pages ([P25](p25.md#encrypted-calls)).

The **Radio system** page's **Call outcomes** shows how each call went: **Recorded**,
**Followed only**, **Ignored**, **Not picked**, **Encrypted**, **Not in file**, **No recorder** or
**Out of band**.

## Pasting from RadioReference

RadioReference's talkgroup tables are free to view, no subscription needed. To use one:

1. Open your system's page in the
   [RadioReference database](https://www.radioreference.com/db/browse/) and find the talkgroup
   tables.
2. Select the tables, from a category heading down to the last row (several categories at once
   is fine), and copy.
3. On the system card, click **Paste from RadioReference…** and paste into the box. If the system
   has a site lock, its System ID and WACN are shown above the box, to check you're on the right
   RadioReference page.
4. Check the preview, then click **Use these** (or **Replace … with …** if the system already had
   talkgroups).

What it reads from the paste:

- Each row's number, mode, alpha tag, description and tag. The `HEX` column is skipped if it's
  there.
- A line on its own above a run of rows (the table's heading, such as "County Fire") becomes those
  talkgroups' `Category`.
- RadioReference's badges, as its page's key says: `Enc` after a mode is full encryption (`D` becomes
  `DE`, `T` becomes `TE`: not recorded); `enc`, lower case, is partial encryption with some clear
  traffic (`D` becomes `De`, `T` becomes `Te`: recorded, its encrypted parts left out). Copied
  glued on (`TEnc`) they read the same. `Online` after a number is skipped.
- A row without a mode gets `D`.

The result is saved as a normal talkgroup file, so **Download** gives you a CSV you can edit and
load again.

## Unit names

A system can have its own names for radio IDs ("Engine 12" for 1234). This is Trunk Recorder's
`unitTagsFile`. On the system card, **Unit names** → **Load CSV…** loads one; **Download** saves it;
**Clear** removes it. Like the talkgroup file, it's kept in the recorder's store, not the config, and
each name remembers where it came from.

To name one radio, open it on the **Radio system** page and click **Name it** (or **Edit names**).
The name is its own line, and a radio's own line always wins over ranges and patterns; clearing it
takes the line out, so a range or pattern may name the radio again. It applies at once, even while
recording.

To name many radios at once, where IDs come in blocks (a county's, an agency's), use **Radios by
range** on the system card, under **Unit names**. Type the IDs and their name, and **Add**:

| Radio IDs | Name | Radio 89152 is named |
|---|---|---|
| `89000-89999` | `DOT Truck` | DOT Truck |
| `89*` | `DOT Truck $1` | DOT Truck 152 |
| `89?*` | `DOT District $1 Truck $2` | DOT District 1 Truck 52 |

A range is two IDs and a dash, both included. In a pattern, `?` is one digit and `*` any number of
digits, as in a talkgroup list; the name can use what each run of them matched as `$1`, `$2` and so
on. The line shows the name it gives an ID it takes, and each one added is listed with **×** to
take it out. They're lines of the same file, so **Download** has them too.

The file has no header. Each line is a unit ID and its name:

```csv
# Fire department radios
1234,Engine 12
1235,Truck 4
0x1C13,Medic 13
8000-8099,Brush
55*,Cruiser $1
/^7(\d{3})$/,Medic $1
```

- A plain number names only that radio. It's decimal: `1013` is radio 1013.
- A number after `0x` is hex, as MDC1200 IDs are programmed: `0x1C13` is radio 7187. It's kept as
  the decimal ID, so **Download** writes `7187,Medic 13`, as Trunk Recorder reads it.
- A range (`8000-8099`) or a pattern of digits (`55*`) names every radio it takes, as **Radios by
  range** adds them (above): `55*` names radio 55123 "Cruiser 123".
- A pattern between slashes is a regular expression matched against the unit ID. The name can use
  its groups as `$1` or `\1`: the line above names radio 7042 "Medic 042". The name is the whole
  name, groups filled in (`/^47/,Console` names 47153 "Console").
- A radio's own line wins wherever it is in the file. Otherwise the first range or pattern that
  takes it wins.
- Lines starting with `#` are skipped, and so are lines whose unit is none of these (a pattern that
  isn't a valid regular expression, an ID after `0x` that isn't hex): the card counts them as
  **unreadable**.

Trunk Recorder reads IDs and regular expressions; it skips ranges and `?`/`*` patterns. To share a
file with it, write those as regular expressions (`55*` is `/^55(\d*)$/`).

Beside it, **Show a radio as** chooses which name wins, between this file and the talker
aliases radios send (below). It is Trunk Recorder's `unitTagsMode`:

| Menu | `mode` | A radio is named by |
|---|---|---|
| **Your name, else its on-air alias** | `user` (default) | this file; failing that, its talker alias |
| **Its on-air alias, else your name** | `ota` | its talker alias; failing that, this file |
| **Your name only** | `user_only` | this file only |
| **Its ID only** | `none` | nothing |

With no unit names file, a radio is named by its talker alias.

```json
"unitNames": { "mode": "ota" }
```

The name chosen goes into each source's `tag` in the call JSON's `srcList`; the talker alias heard,
if any, goes into `tag_ota` whatever the mode. A system's page under **Radio system** shows names next to unit IDs.

Conventional systems take a unit names file too, on their own card.

## Talker aliases

Many P25 radios send their programmed name ("E12 CAPT") along with their unit ID while they talk, or just
after: a *talker alias*. Trunk Recorder Pro reads them on P25 voice channels, Phase 1 and Phase 2, in
Motorola's and Harris's formats, on NXDN voice channels in Kenwood's format (see
[NXDN](nxdn.md#talker-aliases)), and on DMR channels (see [DMR](dmr.md#over-the-air-radio-names)),
and learns them as it goes. There is nothing to turn on.

- Each new or changed alias is logged: `Unit 1234 is "E12 CAPT" (TG 2207)`.
- Aliases are kept per system in the recorder's store, and loaded on every start, so a radio keeps
  its name between runs. **Setup → Data** exports them as a CSV (**Talker aliases**) or deletes them.
- A Trunk Recorder alias file (`unitTagsOTA`) can't be copied in: an old `<shortName>.units.csv` isn't
  read, and the aliases are learned again on the air.
- Encrypted calls are still followed for their aliases, because the alias is usually sent in the
  clear. When a system encrypts that too, the log says so once per talkgroup ("Talkgroup 2207:
  link control is encrypted, so its radios' talker aliases can't be read").

NXDN aliases in any format but Kenwood's aren't read. DMR aliases are read once all of one has
arrived, but none has yet been saved from a real capture.

## Common problems

**"no header row" chip.** The file is in Trunk Recorder's headerless form. It loads fine; the
columns are read in the fixed order. **Download** saves it with a header row added
(`Decimal,Hex,Mode,Alpha Tag,Description,Tag,Category`, plus `Priority` when a row has one).
Ignoring a talkgroup from the **Radio system** page saves no file: it writes that talkgroup's row
in the store.

**"unknown column(s)" chip.** A header isn't one of the names above (check the spelling). The column
is kept but not used.

**Talkgroups recorded that you didn't want.** Turn off **Unlisted talkgroups**, or
mark them ignored.

**A unit name doesn't apply.** Check that **Show a radio as** isn't on **Its on-air alias, else your name** (an
alias wins there) or **Its ID only**, and that no earlier line in the file matches the same ID.
