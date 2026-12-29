<p align="center">
  <img src="assets/logo.svg" width="96" alt="PlanCraft logo">
</p>

<h1 align="center">PlanCraft</h1>

<p align="center">
  <b>Plan the work, then work the plan.</b><br>
  A desktop project planner for tasks, milestones, people and schedules,<br>
  with an AI assistant that can plan right alongside you.
</p>

<p align="center">
  <img alt="100% Rust" src="https://img.shields.io/badge/100%25-Rust-b7410e?style=flat-square&logo=rust">
  <img alt="Windows · macOS · Linux" src="https://img.shields.io/badge/Windows%20%C2%B7%20macOS%20%C2%B7%20Linux-native-1B3A8C?style=flat-square">
  <img alt="License: CC0 1.0" src="https://img.shields.io/badge/license-CC0%201.0-3a3a3a?style=flat-square">
  <img alt="Status: early preview" src="https://img.shields.io/badge/status-early%20preview-F2B11C?style=flat-square">
</p>

<p align="center">
  <a href="#download"><b>Download</b></a> ·
  <a href="#features">Features</a> ·
  <a href="#getting-started">Get started</a> ·
  <a href="#planning-with-an-ai-assistant">AI assistants</a> ·
  <a href="#your-plans-are-safe">Your plans are safe</a>
</p>

<p align="center">
  <a href="https://github.com/rallegretti/PlanCraft/releases/latest"><b>⬇ Download PlanCraft for Windows, macOS or Linux</b></a>
</p>

<br>

![The Gantt Chart with the critical path highlighted](docs/images/gantt.png)

<table>
  <tr>
    <td width="25%" valign="top">
      <h3>📋 Familiar by design</h3>
      Task list, Gantt chart, resource sheet and calendars where you expect them. If you've planned a project before, you already know your way around.
    </td>
    <td width="25%" valign="top">
      <h3>⚡ Native and fast</h3>
      A native app written in Rust. A 200-task plan reschedules in well under a millisecond, so dates update as you type. No browser, no Electron.
    </td>
    <td width="25%" valign="top">
      <h3>🔒 Offline and private</h3>
      Your plans are files on your own disk. No account, no telemetry, and nothing leaves your computer.
    </td>
    <td width="25%" valign="top">
      <h3>🤖 AI-ready</h3>
      A built-in MCP server lets an assistant such as Claude Code plan with you. You see every change live and can undo any of it.
    </td>
  </tr>
</table>

<br>

## Download

> ### 🖥️ What you may see the first time you run PlanCraft
>
> **Windows:** a blue box may say **"Windows protected your PC"**. That is Windows SmartScreen — it appears for any app it hasn't seen many downloads of yet, and it is **not** a report that anything is wrong with PlanCraft. Click **More info**, then **Run anyway**. It only comes back when a new version is released.
>
> **Linux (AppImage):** a message about **FUSE** means your computer lacks the small helper that lets one file run as an app. Nothing is wrong with the download. Either install FUSE (for example `sudo apt install libfuse2` on Ubuntu or Debian), or start PlanCraft like this, with no FUSE needed:
>
> ```bash
> ./PlanCraft-*.AppImage --appimage-extract-and-run
> ```
>
> Both are one-time messages for a build that isn't signed with each operating system's certificate. PlanCraft's Mac downloads are signed and notarized; Windows and Linux packages are not signed yet, and they never ask for an administrator password to install.

PlanCraft is free. Get the latest version from the **[Releases page](https://github.com/rallegretti/PlanCraft/releases/latest)**: scroll down to **Assets** and pick the file for your computer.

| Your computer | File to download | What you get |
|---|---|---|
| **Windows** 10 or 11 (64-bit) | `PlanCraft-<version>-windows-x64.zip` | A folder with PlanCraft in it, ready to run |
| **Mac** with Apple Silicon or Intel, macOS 11 or newer | `PlanCraft-<version>-macos-universal.dmg` | The PlanCraft app, to drag into Applications |
| **Linux** on Intel or AMD (64-bit), the easy way | `PlanCraft-<version>-x86_64.AppImage` | One file that runs PlanCraft, nothing to install |
| **Linux** on Intel or AMD (64-bit), in your applications menu | `plancraft-<version>-linux-x86_64.tar.gz` | An installer that adds PlanCraft to your menu |
| **Linux on ARM** (64-bit: Raspberry Pi 4 or 5, ARM laptops and boards) | `PlanCraft-<version>-aarch64.AppImage` or `plancraft-<version>-linux-aarch64.tar.gz` | The same two choices, for ARM computers |

Each file has a matching `.sha256` file. It's only for checking that a download arrived intact; you don't need it to install.

### Windows

1. Download the `.zip` file.
2. Right-click it in your Downloads folder, choose **Extract All…**, and pick where to keep PlanCraft (your Documents folder is fine).
3. Open the extracted folder and double-click **PlanCraft.exe**.

**The first time you open PlanCraft**, Windows may show a blue box saying *"Windows protected your PC"*. This is Windows SmartScreen, which warns about apps it hasn't seen often — the box at the top of this page explains it. Click **More info**, then **Run anyway**. You only need to do this the first time you open each new version.

To start PlanCraft more easily later, right-click **PlanCraft.exe** and choose **Pin to Start** or **Pin to taskbar**.

### macOS

1. Download the `.dmg` file and double-click it.
2. In the window that opens, drag **PlanCraft** onto the **Applications** folder.
3. Open PlanCraft from Applications, Launchpad or Spotlight.

The same download runs natively on Apple Silicon and Intel Macs. Double-clicking a `.plancraft` file in Finder opens it in PlanCraft.

### Linux

PlanCraft runs on Ubuntu 22.04 or newer, and on other 64-bit distributions from 2022 on. Most Linux computers need the `x86_64` files. ARM computers, such as a Raspberry Pi 4 or 5 running a 64-bit system, need the `aarch64` files instead. Not sure which you have? Run `uname -m` in a terminal: it prints `x86_64` or `aarch64`. The steps below are the same for both. PlanCraft needs graphics with OpenGL ES 3.0 or Vulkan, so it doesn't run well on a Raspberry Pi 3 or older.

**AppImage:** one file you can keep anywhere and run.

1. Download the `.AppImage` file.
2. Allow it to run as a program: right-click it, open **Properties ▸ Permissions** and tick **Allow executing file as program**. Or, in a terminal:
   ```bash
   chmod +x PlanCraft-*.AppImage
   ```
3. Double-click it, or run `./PlanCraft-*.AppImage`.

If it reports that FUSE is missing or it can't mount the AppImage — the box at the top of this page explains this too — either install FUSE (for example `sudo apt install libfuse2` on Ubuntu or Debian), or start it with `--appimage-extract-and-run` added to the command; PlanCraft then unpacks itself to a temporary folder and runs from there.

**Install package:** adds PlanCraft to your applications menu, and makes `.plancraft` files open with it.

1. Download the `.tar.gz` file and extract it:
   ```bash
   tar xzf plancraft-*-linux-*.tar.gz
   ```
2. Run the installer. It installs for your user only, so no password is needed:
   ```bash
   ./plancraft-*-linux-*/install.sh
   ```

To remove it later, run `install.sh --uninstall` from the same folder.

### Running PlanCraft Server in Docker

To share plans for live co-editing from a machine with no desktop, run PlanCraft Server as a container. [docker/INSTALL.md](docker/INSTALL.md) has the steps; use the version that matches your desktop app.

### Updating to a new version

Download the new version and replace the old one the same way: extract the new zip over the old folder on Windows, drag the new app into Applications on a Mac and choose **Replace**, or swap in the new AppImage (or run the new `install.sh`) on Linux. Your plans and settings are kept.

### Building it yourself

If you have [Rust](https://rustup.rs) installed, you can build and run PlanCraft from source:

```bash
git clone https://github.com/rallegretti/PlanCraft.git
```

```bash
cd PlanCraft
```

```bash
cargo run --release -p plancraft-app
```

## Features

### Plan your project

- Break work down into tasks and subtasks, typing straight into the task list like a spreadsheet: drag rows by their number to reorder them, fill a value down the selected rows, and find and replace text across the plan. Select several tasks to change them all at once in Task Information.
- See everything on a **Gantt chart**: drag bars to reschedule, stretch them to change a duration, or drag one task onto another to link them.
- Link tasks so one starts when another finishes, or overlap them with leads and lags. Dates update automatically when anything changes.
- Mark the deadlines that matter and see the **critical path**, the chain of tasks that sets your finish date.
- Add **recurring tasks**, such as a weekly stand-up or a monthly report, and **split** a task to pause its work and resume it later.
- Give a task **elapsed time**, like `3ed` for concrete that cures over a weekend: it runs around the clock, nights and days off included, instead of in working hours.
- **Plan top-down:** type dates or a duration on a summary task to schedule the phase before its details are known. The summary keeps those dates, its tasks start from it, and a thin bar under it shows where they actually fall (red where they run past it).

![Task Information collects every detail of a task in one place](docs/images/task-information.png)

### See how the work flows

The **Network Diagram** shows a box per task, laid out automatically from the links between them, with the critical path in red. Drag from one box to another to link two tasks.

![The Network Diagram](docs/images/network.png)

### Work the plan on a Task Board

Drag cards from *Not Started* to *Done*, add your own columns, and let a column set a task's % complete. Late tasks stand out in red.

![The Task Board](docs/images/board.png)

### Hit your milestones

A milestone is a checkpoint with a **deliverable**, such as "Signed project charter" or "Beta ready", and the tasks that must be done to reach it. The Milestones view shows each one's date, deliverable and progress, and whether it's on track, slipping or late.

![Milestones, each with its deliverable, progress and status](docs/images/milestones.png)

### Manage people and partners

- Add team members, whole teams, partner companies, vendors, contractors and equipment, with their rates.
- Record vacations, holidays and part-time schedules. Work is scheduled around them automatically.
- Spot overbooked people in **Resource Usage** and **Workload**, then let **Level All** spread the work out for you.
- Move work from one person to another by dragging it in the **Team Planner**.

| | |
|---|---|
| ![Resource Usage](docs/images/resource-usage.png) **Resource Usage** shows hours per person per day; overbooked days stand out | ![Team Planner](docs/images/team-planner.png) **Team Planner**: drag work from one person to another |

### Estimate and track progress

- Estimate in hours, with optimistic, likely and pessimistic ranges, or with simple complexity points before anyone is assigned.
- Log hours on a weekly **Timesheet** and turn the time into progress with one click.
- Set a **status date** and run **Update Project** to bring progress up to date, or move work that didn't get done to after the status date.
- Save a **baseline** and compare it with the current plan: what slipped, what costs more, and how the project is trending. Keep up to eleven baselines and compare them side by side.

![The Tracking Gantt compares progress with the baseline](docs/images/tracking.png)

### Critical Chain (optional)

For teams that plan with Critical Chain, **Project ▸ Critical Chain** turns it on for one plan. It stays off otherwise: apart from that button, nothing about it shows until a plan uses it.

- Give tasks a **focused** estimate (the time with no padding, about even odds) and a **safe** one (with the usual padding). The window fills them in from the durations (focused = half, unless you choose another share), and turning it on with none does so first; after that the Critical Chain table shows them, as Focused and Safe columns you can edit.
- Turned on, each task is planned on its focused estimate, people are leveled, and the **critical chain** is found: the longest chain of tasks, counting who waits for whom. The safety taken out of the tasks is pooled into **buffers**: a project buffer before the finish, a feeding buffer where each other chain joins (it never pushes the critical chain), a phase buffer after each phase that ends before a task held by a date rather than a link (a Start No Earlier Than or Must Start On date of its own, or its summary's Start No Earlier Than date), and, if you like, one before each milestone on the chain. Phase buffers move nothing: a phase that, with its buffer, runs past the next phase's date is flagged instead. Buffers show as striped bars, and the critical chain in red.
- The window shows the focused finish (the aggressive date) and the committed finish (the date to promise), and warns about chains no buffer protects. Turning it off puts the plan back.
- **Track the buffers** as work goes on: enter progress as usual, then **Update Buffer Status**. Each buffer gives up what its chain has used, so the dates it protects hold until it runs out, and a **fever chart** plots how much of each buffer is used against how much of its chain is done, in green (on track), yellow (watch it) and red (act now) zones, with a trail of past updates.
- **Finish date odds**: **Simulate** runs the plan a thousand times (fewer for a very large plan), each task taking a duration drawn from its range (between its focused and safe estimates, or from a three-point estimate), and shows how likely the committed and focused finishes are (or, with Critical Chain off, the planned finish), the dates half, eight in ten and nine in ten of the runs finish by, a chart of the finishes, and which tasks most often set the finish. It works for any plan with estimates, and changes nothing in it.
- **With Microsoft Project and AI agents**: a plan exported as Microsoft Project XML carries its estimates, buffers and critical chain in custom fields (Focused Duration, Safe Duration, Buffer Type, Critical Chain), which Microsoft Project keeps and shows; opening the file in PlanCraft turns Critical Chain back on. AI agents connected over MCP can set estimates, turn it on and off, update buffer status and run the finish date odds.

### Print and share

Print any view with a live print preview, or save it as a **PDF**: the Gantt charts, task and resource tables, the Network Diagram, the Task Board and, for a Critical Chain plan, a report of its buffers, fever chart and finish date odds. Choose the paper, orientation and scale, how many pages wide it spreads, and your own headers and footers.

![The Print window, here printing the Task Board](docs/images/print-preview.png)

### Write in any language

Name tasks, people and anything else in your own language: Chinese, Japanese, Korean, Hebrew, Russian, Greek, Thai and many more. PlanCraft uses the fonts already on your computer, on screen and in PDFs, and right-to-left text reads right to left.

![Task names in several languages](docs/images/languages.png)

### Work with Microsoft Project

Open a Microsoft Project XML file (`.xml`) to import it, and use **File ▸ Export Microsoft Project XML…** to hand your plan to Microsoft Project or other planning tools. Tasks, outline, links, calendars, resources, assignments, baselines and custom fields come across, and PlanCraft tells you about anything the other side has no place for.

### Bring in a task list from Excel or CSV

Started your plan in a spreadsheet? Open it with **File ▸ Open** (or **File ▸ Import Excel or CSV…**): Excel (`.xlsx`) and CSV files work; save an older `.xls` or a LibreOffice `.ods` file as `.xlsx` or CSV first. PlanCraft shows the first rows and guesses what each column holds from its heading (task name, duration, start, finish, predecessors, people, % complete, outline level or WBS, milestone, notes); change any guess before you import. Your list becomes a new plan with its links, people and progress, and PlanCraft tells you about anything it couldn't read.

To add rows to a plan that's already open, copy them in Excel, LibreOffice Calc or Google Sheets and press **Ctrl+V** in the Gantt Chart (or another view with the task table). They're pasted as new tasks above the selected row (at the end when nothing is selected):

- **Columns:** with a heading row (a "Name" or "Task Name" heading, say), the columns are matched by their headings, as an import does. Without one, they're read in the order of the table's columns from Task Name on, so a single column of names becomes a task per line. Cells in columns a paste can't fill (such as Work or Cost) are left out, and the note after the paste says so.
- **Links:** predecessors refer to an ID column when the rows have one; without it, to the pasted rows counted from 1. Links to rows you didn't copy are left out.
- **Dates:** a start date later than the schedule would give becomes a Start No Earlier Than constraint, as in an import. Dates like 03/04/2027 are read day first or month first from the other dates when they tell (a day above 12, or dots as in 03.04.2027), and otherwise in your computer's regional order; the note says which.
- **People** the plan doesn't have yet are added as resources, and one Undo takes the paste back.

**Ctrl+C** works the other way: the selected tasks paste into a spreadsheet as a table with a heading row, the ID, the outline level (when the tasks have more than one), the shown table's columns, and dates a spreadsheet reads as dates. Pasting PlanCraft's own copy back into PlanCraft pastes the full tasks, with their links, assignments and fields; pasted into a text box, it gives the task names.

### Work across projects

- Make a task in one project depend on a task in another project file. When the other project slips, yours picks up the new dates the next time you open it or refresh links.
- Open several projects at once in tabs.
- Share a folder of plans for live co-editing, and put a `plancraft://open?server=…&plan=…` link on a web page: one click opens that plan's Open from Server window, filled in and waiting for the password. The link never carries one.

### Make it yours

- Light and **dark mode**, following your system or chosen under **View ▸ Theme**.
- Thirteen views (Gantt Chart, Tracking Gantt, Multiple Baselines Gantt, Network Diagram, Task Board, Task Usage, Calendar, Milestones, Resource Sheet, Resource Usage, Workload, Team Planner and Timesheet), with filters, search, grouping and your own columns and custom fields.
- Undo and redo up to 200 steps, and export the task list to CSV for spreadsheets (PlanCraft reads its tasks, outline, links, people and progress back in).

| | |
|---|---|
| ![Dark mode](docs/images/gantt-dark.png) **Dark mode**, here with the critical path shown | ![Calendar](docs/images/calendar.png) **Calendar** gives a month-at-a-glance view |
| ![Workload](docs/images/workload.png) **Workload** compares each person's planned hours with the hours they have | ![Start Page](docs/images/start-page.png) **Start Page** opens your recent projects or starts a new one |

## Getting started

1. **Try the sample.** On the Start Page, choose **Sample project** to explore a ready-made product launch with milestones, a team and some progress.
2. **Start your own.** Choose **Blank project**, then type task names into the task list. Press **Insert** to add a task above the selected one.
3. **Organize.** Select tasks and press **Alt+Shift+→** to indent them under a summary task.
4. **Link.** Select tasks in order and press **Ctrl+F2**, or drag one bar onto another in the chart. Selecting whole phases, summaries included, links their tasks one after another (a summary is never linked to its own tasks).
5. **Assign people.** Type names into the *Resource Names* column; new names are added to your team automatically. You can also use **Resource ▸ Assign Resources**.
6. **Add milestones.** Use **Task ▸ Milestone**, then open it (double-click) to set its deliverable and the tasks that make it up.
7. **Track progress.** Use the % complete buttons or **On Track** on the Task toolbar, log hours in the **Timesheet** view, or use **Project ▸ Update Project** to update everything as of the status date.

### Handy shortcuts

| Shortcut | Does |
|---|---|
| `Insert` | Add a task |
| `Delete` | Clear the selected cell; on a row number or in the Task Name column, remove the task |
| `F2`, or just start typing | Edit the selected cell |
| `Alt+Shift+→` / `Alt+Shift+←` | Indent / outdent |
| `Alt+Shift+↑` / `Alt+Shift+↓` | Move a task up / down (or drag its row number) |
| `Ctrl+C` / `Ctrl+X` / `Ctrl+V` | Copy, cut and paste tasks; in a view with the task table, Ctrl+V also pastes rows copied from a spreadsheet as new tasks |
| `Ctrl+D` | Fill down: copy the top selected cell into the selected cells below it |
| `Ctrl+F` / `Ctrl+H` | Find / replace (on a Mac, Cmd+Option+F replaces: Cmd+H hides the app) |
| `F5` | Go to a task ID or a date |
| `Ctrl+F2` / `Ctrl+Shift+F2` | Link / unlink the selected tasks |
| `Shift+F2` | Task Information (several tasks selected: change them all at once) |
| `Ctrl+Z` / `Ctrl+Y` | Undo / redo |
| `Ctrl+S` | Save |
| `Ctrl` + mouse wheel | Zoom the timeline in and out |
| `Shift` + mouse wheel | Scroll the chart through time |

On a Mac, use `Cmd` instead of `Ctrl`.

## Planning with an AI assistant

PlanCraft has built-in support for the **Model Context Protocol (MCP)**, the open standard AI assistants use to work with apps. Once connected, you can ask things like:

> *"Plan a website redesign with design, build and launch phases, about eight weeks, for Ana, Ben and our design agency."*

> *"Who's overbooked next week, and what would you move?"*

> *"Log 6 hours for Ben on Backend services yesterday and tell me how the Beta milestone is looking."*

**To connect Claude Code to the PlanCraft window:**
1. In PlanCraft, open **Project ▸ AI Agents** and click **Start server**. You can tick *Start automatically* so it's always ready.
2. Copy the command the panel shows you and run it once. It looks like this, with the path to PlanCraft on your computer:
   ```bash
   claude mcp add plancraft -- /path/to/plancraft mcp --attach
   ```
   With the AppImage, the path is the `.AppImage` file itself.

Changes the AI makes appear in the window as they happen. They're marked with ⚡ in **View ▸ History**, and **Ctrl+Z** undoes them like your own edits.

The connection is private to you: each time the server starts it creates a new secret key, kept in a file only your user account can read, and PlanCraft refuses requests that don't carry it. Other apps that connect over HTTP can use the address and key shown in the panel.

AI assistants can also work on project files without the window open. The AI Agents panel shows the exact command to use, and [docs/MCP.md](docs/MCP.md) lists everything an assistant can do.

> Only connect assistants you trust. They can change your plans and save files.

## Your plans are safe

- **Saving never corrupts a file.** PlanCraft writes the new version alongside the old one and swaps them in a single step, so a crash or power cut mid-save leaves you with either the old plan or the new one, never a broken file.
- **Recovery copies.** While you work, PlanCraft keeps a copy of unsaved changes. If it ever closes unexpectedly, the Start Page offers to restore them.
- **Built not to crash.** If something goes wrong inside PlanCraft, the action that failed is undone and you get a message instead of losing your work.
- **Files from others are checked.** A damaged or unusual file is opened as far as it safely can be: out-of-range values are corrected and PlanCraft tells you what it changed.
- **Plans in shared folders.** If someone saves a plan you have open, PlanCraft notices within seconds: it reloads the plan (Undo brings back what you had), or, if you have unsaved changes, lets you choose which version to keep. A plan someone else already has open says who has it as soon as you open it.
- **Private by default.** New plan files, settings and recovery copies are readable only by your user account on macOS and Linux, because plans hold people's names and rates.

## Your files

Projects are saved as `.plancraft` files. They are plain text, so they work well with backup tools and version control, and you can open the same project on any computer running PlanCraft.

While a plan is open, a small hidden file next to it (`.NAME.plancraft.lock`) tells other copies of PlanCraft who has it open. It is removed when the plan is closed; one left behind by a crash is ignored after a few minutes. With version control, ignore it (`.*.plancraft.lock` in `.gitignore`).

To exchange plans with Microsoft Project, use Microsoft Project XML (`.xml`):

- **Importing:** open the `.xml` file with **File ▸ Open**. It opens as a new, unsaved plan; save it to keep it as a `.plancraft` file. A message lists anything PlanCraft could not carry over, such as a recurring task's repeat pattern (its occurrences are kept as ordinary tasks).
- **Exporting:** **File ▸ Export Microsoft Project XML…** writes your plan as `.xml`. PlanCraft-only details, such as three-point estimates, Task Board columns and planned splits, have no place in that format and are listed when you export. Critical Chain travels in custom fields: buffers are ordinary tasks there, marked with their kind, and opening the file again turns the mode back on, and turning it off afterwards puts tasks back on the durations they had (the fever chart's past updates stay behind). Changes to those fields made in Microsoft Project are not taken in: PlanCraft keeps its own and says so.
- **Costs in files from PlanCraft 0.11.1 or earlier:** those versions wrote fixed costs, costs per use, cost-resource amounts and baseline costs 100 times too low (Microsoft Project stores money in hundredths, and they didn't). Opening such a file now shows those amounts 100 times too small. If you still have the `.plancraft` plan, export it again; otherwise multiply those amounts by 100 after importing. Rates per hour were always right.
- **Updating from a changed file:** when someone keeps working on the plan in Microsoft Project, **File ▸ Update from Microsoft Project XML…** takes in what changed there. A plan imported from a `.xml` file remembers that file and what it held, so PlanCraft knows which side changed what:
  - Values changed only in Project are ticked.
  - Values you changed in PlanCraft and not in Project are kept, and aren't listed.
  - Values changed in both places are listed unticked, with both values side by side: tick the ones where Project's value should win.
  - Tasks, resources and assignments added or removed in Project are listed too, and so are changes to the task order and outline.

  Tasks are matched by Project's unique IDs, so renaming or moving a task in Project is a change to that task, not a new one. A ticked removal deletes that item from your plan. **Apply** takes in what's ticked as one step that **Undo** takes back, and from then on the plan is linked to the file as it is now: changes you leave unticked aren't offered again unless Project changes them once more.

  The file can be in another folder or have another name (an email attachment, say): PlanCraft recognises it as the same plan. A file that isn't, or a plan that was never imported from a `.xml` file, is compared by task name and outline instead; then PlanCraft can't tell which side changed a value, so it ticks the file's values, and a task named differently can be matched by hand. Exporting doesn't link a plan to the exported file. A plan opened from a PlanCraft Server can't be updated this way: save a copy of it first.
- **Saving back to a Project file:** **File ▸ Save Back to Microsoft Project XML…** writes your changes into the `.xml` file the plan is linked to, so the people working in Microsoft Project get them. A window lists what changes in the file before anything is written. If the file is open in Project, close it there first, and open it again afterwards.
  - Only the tasks, resources, assignments and calendars you changed are rewritten, and only the values PlanCraft keeps. Everything else in the file stays as it was: Project's unique IDs and GUIDs, hyperlinks, WBS codes, enterprise fields, links to other projects and settings PlanCraft doesn't use. Row numbers and outline numbers follow the plan's order.
  - Tasks, resources and assignments you added are added, and the ones you deleted are deleted; a custom field you deleted is taken out of the file too. Tasks from the file that you chose not to take in stay in the file.
  - If the file was changed in Project since you last updated from it, PlanCraft asks you to update from it first, so nothing changed in Project is overwritten. If nothing changed in the plan, nothing is written.
  - **Save to Another File…** writes the result to a new file and leaves the original as it is. Either way, the plan is then linked to the file it wrote; save the plan to keep that link.
  - Save Back refuses a few files it can't write safely: a plan opened from a PlanCraft Server (save a copy of it first), and Project files whose tasks or resources lack unique IDs of their own or that write element names with a namespace prefix. Export them instead.

To bring in a task list from a spreadsheet, open the `.xlsx` or `.csv` file with **File ▸ Open** (save an older `.xls` or a LibreOffice `.ods` file in one of those formats first):

- **Choosing columns:** the Import Spreadsheet window shows the first rows and what PlanCraft guessed each column holds. Pick another field for any column, or leave it out. For dates like 03/04/2026, say whether the month or the day comes first (PlanCraft guesses from your dates).
- **What comes across:** each row with a task name becomes a task. Predecessors refer to the ID column (or, without one, to the row number), like `3` or `3FS+2d`. A start date later than the schedule would give keeps the task on that date with a Start No Earlier Than constraint. People named in the resource column become resources.
- **After importing:** it opens as a new, unsaved plan; save it to keep it as a `.plancraft` file. A message lists anything that couldn't be read, such as a duration PlanCraft didn't understand or columns you left out.

## License

PlanCraft is free and open source, dedicated to the public domain under [CC0 1.0 Universal](LICENSE).

---

<sub>Developers: see [docs/BUILDING.md](docs/BUILDING.md) for building release packages and [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for how PlanCraft is put together.</sub>
