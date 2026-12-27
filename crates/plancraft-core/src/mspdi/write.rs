//! PlanCraft → MSPDI. Elements are written in the schema's order. What MSPDI cannot carry is
//! described in the returned notes.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::dates::prelude::*;

use super::chain::{self, ChainField};
use super::codes::{self, Slot};
use super::xml::Writer;
use crate::calendar::{CalendarException, TimeRange, WorkWeek};
use crate::custom::{CustomFieldKind, CustomValue};
use crate::duration::{Lag, Minutes, best_unit};
use crate::ids::{CalendarId, CustomFieldId, ResourceId, TaskId};
use crate::model::*;

/// The most working times a day may have in MSPDI.
const MAX_TIMES: usize = 5;
/// How many years a yearly exception is written for.
const YEARLY_OCCURRENCES: i32 = 100;

/// Numbering an export keeps from a file it is written into (Save Back to Project XML).
#[derive(Clone, Debug, Default)]
pub struct Numbering {
    /// Each work resource's own calendar's unique id; others are numbered after every calendar.
    pub resource_calendars: HashMap<ResourceId, i64>,
    /// The custom field id (slot) each field keeps; others take the first slot of their kind
    /// not in `fields_used`.
    pub fields: HashMap<CustomFieldId, u32>,
    /// Custom field ids the file uses already.
    pub fields_used: std::collections::HashSet<u32>,
    /// The largest calendar unique id the file uses.
    pub calendar_floor: i64,
    /// The custom field id (slot) each Critical Chain field keeps.
    pub chain: HashMap<ChainField, u32>,
}

/// What a task row writes of Critical Chain data: each field's slot, the critical chain, and
/// the row holding the settings.
struct ChainOut {
    slots: HashMap<ChainField, u32>,
    on_chain: HashSet<TaskId>,
    settings: Option<(TaskId, String)>,
}

/// The first slot of `kind` not taken, counting on from `used`.
fn free_slot(kind: CustomFieldKind, used: &mut HashMap<CustomFieldKind, usize>, taken: &mut HashSet<u32>) -> Option<(u32, Slot)> {
    loop {
        let n = used.entry(kind).or_insert(0);
        *n += 1;
        let slot = Slot { kind, number: *n };
        match codes::field_id(slot) {
            Some(fid) if taken.contains(&fid) => continue,
            Some(fid) => {
                taken.insert(fid);
                break Some((fid, slot));
            }
            None => break None,
        }
    }
}

/// Writes a plan as an MSPDI document. Returns the XML and notes on what it leaves out.
pub fn export(p: &Project) -> (String, Vec<String>) {
    export_with(p, &Numbering::default())
}

/// [`export`], keeping `numbering`.
pub fn export_with(p: &Project, numbering: &Numbering) -> (String, Vec<String>) {
    let mut notes: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut note = |m: &'static str| *notes.entry(m).or_insert(0) += 1;
    let mut w = Writer::new();
    w.open_ns("Project", Some(codes::NAMESPACE));
    w.leaf("SaveVersion", codes::SAVE_VERSION);
    w.leaf("Name", &p.name);
    w.leaf("Title", &p.name);
    if !p.company.is_empty() {
        w.leaf("Company", &p.company);
    }
    if !p.manager.is_empty() {
        w.leaf("Manager", &p.manager);
    }
    if !p.author.is_empty() {
        w.leaf("Author", &p.author);
    }
    w.leaf("ScheduleFromStart", 1);
    w.leaf("StartDate", codes::datetime_text(p.start));
    if let Some(f) = p.sched.finish {
        w.leaf("FinishDate", codes::datetime_text(f));
    }
    let mpd = p.settings.time.minutes_per_day.max(1);
    w.leaf("CriticalSlackLimit", p.settings.critical_slack / mpd);
    w.leaf("CurrencyDigits", 2);
    w.leaf("CurrencySymbol", &p.settings.currency);
    w.leaf("CurrencyCode", codes::currency_code(&p.settings.currency));
    w.leaf("CurrencySymbolPosition", 0);

    // Calendars: base calendars keep their ids; each resource gets a calendar of its own based on
    // its base calendar, with its personal exceptions, numbered after them.
    let base_uid = |id: CalendarId| i64::from(id.0);
    let mut next_uid = p
        .calendars
        .iter()
        .map(|c| i64::from(c.id.0))
        .chain(numbering.resource_calendars.values().copied())
        .max()
        .unwrap_or(0)
        .max(numbering.calendar_floor);
    let resource_cal: HashMap<ResourceId, i64> = p
        .resources
        .iter()
        .filter(|r| r.kind == ResourceType::Work)
        .map(|r| match numbering.resource_calendars.get(&r.id) {
            Some(uid) => (r.id, *uid),
            None => {
                next_uid = next_uid.saturating_add(1);
                (r.id, next_uid)
            }
        })
        .collect();
    w.leaf("CalendarUID", base_uid(p.base_calendar().id));
    w.leaf("DefaultStartTime", codes::time_text(p.settings.time.default_start_time));
    w.leaf("DefaultFinishTime", codes::time_text(p.settings.time.default_finish_time));
    w.leaf("MinutesPerDay", p.settings.time.minutes_per_day);
    w.leaf("MinutesPerWeek", p.settings.time.minutes_per_week);
    w.leaf("DaysPerMonth", p.settings.time.days_per_month);
    w.leaf("DefaultTaskType", 0);
    w.leaf("DurationFormat", codes::format_code(p.settings.duration_unit, false, false));
    w.leaf("WorkFormat", 2);
    w.leaf("HonorConstraints", 1);
    w.leaf("NewTasksEffortDriven", 0);
    w.leaf("NewTasksEstimated", 1);
    w.leaf("WeekStartDay", 1);
    w.leaf("BaselineForEarnedValue", p.settings.earned_value_baseline);
    if let Some(d) = p.status_date {
        w.leaf("StatusDate", codes::datetime_text(d.and_time(Time::MIN)));
    }

    // Custom fields: the first fields of each kind take Text1, Text2, … (and Number1, …).
    let mut slots: HashMap<CustomFieldId, (u32, CustomFieldKind)> = HashMap::new();
    let mut used: HashMap<CustomFieldKind, usize> = HashMap::new();
    let mut taken: HashSet<u32> =
        numbering.fields_used.iter().chain(numbering.fields.values()).chain(numbering.chain.values()).copied().collect();
    let mut defs: Vec<(u32, Slot, String, &[String])> = Vec::new();
    for f in &p.custom_fields {
        let kept = numbering.fields.get(&f.id).and_then(|fid| codes::slot_of(*fid).filter(|s| s.kind == f.kind).map(|s| (*fid, s)));
        match kept.or_else(|| free_slot(f.kind, &mut used, &mut taken)) {
            Some((fid, slot)) => {
                slots.insert(f.id, (fid, f.kind));
                let alias = chain::alias_of_plan_field(&f.name, f.kind);
                if alias != f.name {
                    note(
                        "custom fields named like Critical Chain fields were written with \"(field)\" after their names (PlanCraft reads them back as they were)",
                    );
                }
                defs.push((fid, slot, alias, &f.choices));
            }
            None => note("custom fields beyond the number Microsoft Project has of their kind were left out"),
        }
    }
    let chain_out = chain_fields(p, numbering, &mut used, &mut taken, &mut defs, &mut note);
    if !defs.is_empty() {
        w.open("ExtendedAttributes");
        for (fid, slot, name, choices) in &defs {
            w.open("ExtendedAttribute");
            w.leaf("FieldID", fid);
            w.leaf("FieldName", slot.field_name());
            w.leaf("CFType", codes::cf_type_code(slot.kind));
            w.leaf("ElemType", 20);
            w.leaf("UserDef", 1);
            w.leaf("Alias", name);
            if !choices.is_empty() {
                w.leaf("RestrictValues", 1);
                w.open("ValueList");
                for (i, c) in choices.iter().enumerate() {
                    w.open("Value");
                    w.leaf("ID", i + 1);
                    w.leaf("Value", c);
                    w.close("Value");
                }
                w.close("ValueList");
            }
            w.close("ExtendedAttribute");
        }
        w.close("ExtendedAttributes");
    }

    w.open("Calendars");
    for c in &p.calendars {
        w.open("Calendar");
        w.leaf("UID", base_uid(c.id));
        w.leaf("Name", &c.name);
        w.leaf("IsBaseCalendar", 1);
        week(&mut w, &c.week, &mut note);
        exceptions(&mut w, &c.exceptions, &mut note);
        w.close("Calendar");
    }
    for r in &p.resources {
        let Some(uid) = resource_cal.get(&r.id) else { continue };
        w.open("Calendar");
        w.leaf("UID", uid);
        w.leaf("Name", &r.name);
        w.leaf("IsBaseCalendar", 0);
        w.leaf("BaseCalendarUID", base_uid(r.calendar.unwrap_or(p.base_calendar().id)));
        exceptions(&mut w, &r.exceptions, &mut note);
        w.close("Calendar");
    }
    w.close("Calendars");

    w.open("Tasks");
    // The project summary task (outline level 0).
    w.open("Task");
    w.leaf("UID", 0);
    w.leaf("ID", 0);
    w.leaf("Name", &p.name);
    w.leaf("OutlineLevel", 0);
    if let Some(s) = p.sched.start {
        w.leaf("Start", codes::datetime_text(s));
    }
    if let Some(f) = p.sched.finish {
        w.leaf("Finish", codes::datetime_text(f));
    }
    w.leaf("Summary", 1);
    w.close("Task");
    for (i, t) in p.tasks.iter().enumerate() {
        task(&mut w, p, i, t, &slots, &chain_out, &mut note);
    }
    w.close("Tasks");

    w.open("Resources");
    for (i, r) in p.resources.iter().enumerate() {
        w.open("Resource");
        w.leaf("UID", r.id.0);
        w.leaf("ID", i + 1);
        w.leaf("Name", &r.name);
        w.leaf("Type", if r.kind == ResourceType::Material { 0 } else { 1 });
        if !r.initials.is_empty() {
            w.leaf("Initials", &r.initials);
        }
        if !r.material_label.is_empty() {
            w.leaf("MaterialLabel", &r.material_label);
        }
        if !r.group.is_empty() {
            w.leaf("Group", &r.group);
        }
        if !r.email.is_empty() {
            w.leaf("EmailAddress", &r.email);
        }
        // The schema's sequence puts AccrueAt between CanLevel and Work (RESOURCE_ORDER in
        // save_back.rs), before the rate block; the schema allows it on every kind of resource,
        // so a cost resource's accrual round-trips too.
        w.leaf("AccrueAt", codes::accrual_code(r.accrual));
        if r.kind != ResourceType::Cost {
            w.leaf("MaxUnits", r.max_units);
            w.leaf("StandardRate", r.standard_rate);
            if r.kind == ResourceType::Work {
                w.leaf("StandardRateFormat", 2);
                w.leaf("OvertimeRate", r.overtime_rate);
                w.leaf("OvertimeRateFormat", 2);
            }
            w.leaf("CostPerUse", codes::money_text(r.cost_per_use));
        }
        if let Some(uid) = resource_cal.get(&r.id) {
            w.leaf("CalendarUID", uid);
        }
        if !r.notes.is_empty() {
            w.leaf("Notes", &r.notes);
        }
        if !r.hyperlink.is_empty() {
            w.leaf("Hyperlink", &r.hyperlink);
        }
        if !r.hyperlink_address.is_empty() {
            w.leaf("HyperlinkAddress", &r.hyperlink_address);
        }
        if r.kind == ResourceType::Cost {
            w.leaf("IsCostResource", 1);
        }
        if !r.availability.is_empty() {
            w.open("AvailabilityPeriods");
            for a in &r.availability {
                w.open("AvailabilityPeriod");
                if let Some(f) = a.from {
                    w.leaf("AvailableFrom", codes::datetime_text(f.and_time(Time::MIN)));
                }
                if let Some(t) = a.to {
                    w.leaf("AvailableTo", codes::datetime_text(t.and_hms_opt(23, 59, 0).unwrap_or(t.and_time(Time::MIN))));
                }
                // AvailableUnits is a percentage.
                w.leaf("AvailableUnits", a.units * 100.0);
                w.close("AvailabilityPeriod");
            }
            w.close("AvailabilityPeriods");
        }
        w.close("Resource");
    }
    w.close("Resources");

    w.open("Assignments");
    let tasks: HashMap<TaskId, &Task> = p.tasks.iter().map(|t| (t.id, t)).collect();
    let mut tracked: HashMap<(TaskId, ResourceId), Minutes> = HashMap::new();
    for e in &p.time_entries {
        let v = tracked.entry((e.task, e.resource)).or_insert(0);
        *v = v.saturating_add(e.minutes);
    }
    let assigned: std::collections::HashSet<(TaskId, ResourceId)> = p.assignments.iter().map(|a| (a.task, a.resource)).collect();
    if !p.time_entries.is_empty() {
        note("logged time entries were written as the assignments' actual work");
    }
    if p.time_entries.iter().any(|e| !assigned.contains(&(e.task, e.resource))) {
        note("logged time of people not assigned to the task was left out");
    }
    for a in &p.assignments {
        w.open("Assignment");
        w.leaf("UID", a.id.0);
        w.leaf("TaskUID", a.task.0);
        w.leaf("ResourceUID", a.resource.0);
        let actual = a.actual_work.saturating_add(tracked.get(&(a.task, a.resource)).copied().unwrap_or(0));
        if actual > 0 {
            w.leaf("ActualWork", codes::duration_text(actual));
        }
        if a.cost != 0.0 {
            w.leaf("Cost", codes::money_text(a.cost));
        }
        let t = tasks.get(&a.task);
        if let Some(f) = t.and_then(|t| t.sched.finish) {
            w.leaf("Finish", codes::datetime_text(f));
        }
        if let Some(s) = t.and_then(|t| t.sched.start) {
            w.leaf("Start", codes::datetime_text(s));
        }
        w.leaf("Units", a.units);
        w.leaf("Work", codes::duration_text(a.work));
        w.leaf("WorkContour", codes::contour_code(a.contour));
        w.close("Assignment");
    }
    w.close("Assignments");
    w.close("Project");

    if p.tasks.iter().any(|t| t.estimate.is_some()) {
        note("work estimates (points, three-point) were left out; durations and work are kept");
    }
    if p.tasks.iter().any(|t| !t.members.is_empty()) {
        note("milestone members were written as finish-to-start links from those tasks to the milestone");
    }
    if p.tasks.iter().any(|t| !t.deliverable.is_empty()) {
        note("milestone deliverables were left out");
    }
    if p.tasks.iter().any(|t| !t.gaps.is_empty() || !t.splits.is_empty()) {
        note("split tasks were written without their splits");
    }
    if p.tasks.iter().any(|t| t.recurrence.is_some()) {
        note("recurring tasks were written as summary tasks with their occurrences; the repeat pattern was left out");
    }
    if p.ccpm.as_ref().is_some_and(|c| !c.history.is_empty()) {
        note("the buffer history (the fever chart's trail) was left out");
    }
    if p.ccpm.as_ref().is_some_and(|c| !c.added_links.is_empty()) {
        note("links Critical Chain mode added where a chain waits for a resource were written as ordinary links");
    }
    if p.tasks.iter().any(|t| t.board_status.is_some() || !t.show_on_board) {
        note("Task Board columns were left out");
    }
    if p.resources.iter().any(|r| r.kind != ResourceType::Work && (r.calendar.is_some() || !r.exceptions.is_empty())) {
        note("calendars of material and cost resources were left out");
    }
    if p.resources.iter().any(|r| r.category != ResourceCategory::TeamMember) {
        note("resource categories were left out");
    }
    let out: Vec<String> = notes.into_iter().map(|(m, n)| if n > 1 { format!("{m} ({n} times)") } else { m.to_string() }).collect();
    (w.finish(), out)
}

/// A leveling delay as an integer in the unit of its format (the schema's type is an integer):
/// whole days (7) or hours (5) when it divides evenly, otherwise minutes (3).
fn leveling_delay(minutes: Minutes, minutes_per_day: Minutes) -> (Minutes, i64) {
    let day = minutes_per_day.max(1);
    if minutes % day == 0 {
        (minutes / day, 7)
    } else if minutes % 60 == 0 {
        (minutes / 60, 5)
    } else {
        (minutes, 3)
    }
}

fn week(w: &mut Writer, week: &WorkWeek, note: &mut impl FnMut(&'static str)) {
    use crate::dates::Weekday::*;
    w.open("WeekDays");
    for d in [Sunday, Monday, Tuesday, Wednesday, Thursday, Friday, Saturday] {
        w.open("WeekDay");
        w.leaf("DayType", codes::weekday_code(d));
        times(w, week.day(d), note);
        w.close("WeekDay");
    }
    w.close("WeekDays");
}

/// `DayWorking` and `WorkingTimes`: at most five, so more are joined across their shortest
/// breaks (which then count as working time).
fn times(w: &mut Writer, ranges: &[TimeRange], note: &mut impl FnMut(&'static str)) {
    w.leaf("DayWorking", u8::from(!ranges.is_empty()));
    if ranges.is_empty() {
        return;
    }
    let mut list: Vec<TimeRange> = ranges.to_vec();
    if list.len() > MAX_TIMES {
        note("days with more than five working times were written with their shortest breaks worked");
    }
    while list.len() > MAX_TIMES {
        let shortest = list
            .windows(2)
            .enumerate()
            .min_by_key(|(_, p)| p.get(1).map_or(0, |b| b.start).saturating_sub(p.first().map_or(0, |a| a.end)))
            .map(|(i, _)| i);
        let Some(i) = shortest else { break };
        let Some(next) = list.get(i + 1).copied() else { break };
        if let Some(r) = list.get_mut(i) {
            r.end = next.end;
        }
        list.remove(i + 1);
    }
    w.open("WorkingTimes");
    for r in list {
        w.open("WorkingTime");
        w.leaf("FromTime", codes::time_text(r.start));
        w.leaf("ToTime", codes::time_text(r.end));
        w.close("WorkingTime");
    }
    w.close("WorkingTimes");
}

fn exceptions(w: &mut Writer, list: &[CalendarException], note: &mut impl FnMut(&'static str)) {
    if list.is_empty() {
        return;
    }
    w.open("Exceptions");
    for e in list {
        if e.yearly && e.start == e.end {
            // Every year on this day (Type 2: yearly by day of the month).
            w.open("Exception");
            w.leaf("EnteredByOccurrences", 1);
            w.open("TimePeriod");
            w.leaf("FromDate", codes::datetime_text(e.start.and_time(Time::MIN)));
            let last = shift_year(e.start, YEARLY_OCCURRENCES - 1).unwrap_or(e.end);
            w.leaf("ToDate", codes::datetime_text(last.and_hms_opt(23, 59, 0).unwrap_or(last.and_time(Time::MIN))));
            w.close("TimePeriod");
            w.leaf("Occurrences", YEARLY_OCCURRENCES);
            w.leaf("Name", &e.name);
            w.leaf("Type", 2);
            w.leaf("Period", 1);
            w.leaf("Month", e.start.month0());
            w.leaf("MonthDay", e.start.day32());
            times(w, &e.working, note);
            w.close("Exception");
            continue;
        }
        let years = if e.yearly {
            note("yearly calendar exceptions longer than a day were written for 20 years");
            20
        } else {
            1
        };
        for y in 0..years {
            let (Some(start), Some(end)) = (shift_year(e.start, y), shift_year(e.end, y)) else { continue };
            w.open("Exception");
            w.leaf("EnteredByOccurrences", 0);
            w.open("TimePeriod");
            w.leaf("FromDate", codes::datetime_text(start.and_time(Time::MIN)));
            w.leaf("ToDate", codes::datetime_text(end.and_hms_opt(23, 59, 0).unwrap_or(end.and_time(Time::MIN))));
            w.close("TimePeriod");
            w.leaf("Occurrences", 1);
            w.leaf("Name", &e.name);
            w.leaf("Type", 1);
            w.leaf("Period", 1);
            times(w, &e.working, note);
            w.close("Exception");
        }
    }
    w.close("Exceptions");
}

fn shift_year(d: Date, years: i32) -> Option<Date> {
    let y = d.year32().checked_add(years)?;
    d.with_year(y).or_else(|| crate::dates::ymd(y, d.month32(), 28))
}

fn task(
    w: &mut Writer,
    p: &Project,
    row: usize,
    t: &Task,
    slots: &HashMap<CustomFieldId, (u32, CustomFieldKind)>,
    chain_out: &ChainOut,
    note: &mut impl FnMut(&'static str),
) {
    let s = &p.settings;
    w.open("Task");
    w.leaf("UID", t.id.0);
    w.leaf("ID", row + 1);
    w.leaf("Name", &t.name);
    // Not in the 2007 schema: named after the Task.Active and Task.Manual fields, before Type.
    if !t.active {
        w.leaf("Active", 0);
    }
    if t.mode == ScheduleMode::Manual {
        w.leaf("Manual", 1);
    }
    w.leaf("Type", codes::task_type_code(t.task_type));
    w.leaf("WBS", p.wbs(row));
    w.leaf("OutlineNumber", p.wbs(row));
    w.leaf("OutlineLevel", t.outline_level);
    w.leaf("Priority", t.priority);
    if let Some(v) = t.sched.start {
        w.leaf("Start", codes::datetime_text(v));
    }
    if let Some(v) = t.sched.finish {
        w.leaf("Finish", codes::datetime_text(v));
    }
    let duration = if t.sched.is_summary { t.sched.duration } else { t.duration };
    w.leaf("Duration", codes::duration_text(duration));
    w.leaf("DurationFormat", codes::format_code(s.duration_unit, t.elapsed && !t.sched.is_summary, t.estimated));
    w.leaf("Work", codes::duration_text(t.sched.work));
    if let Some(v) = t.sched.stop {
        w.leaf("Stop", codes::datetime_text(v));
    }
    if let Some(v) = t.sched.resume {
        w.leaf("Resume", codes::datetime_text(v));
    }
    w.leaf("EffortDriven", u8::from(t.effort_driven));
    w.leaf("Recurring", u8::from(t.recurrence.is_some()));
    w.leaf("Estimated", u8::from(t.estimated));
    w.leaf("Milestone", u8::from(t.is_milestone()));
    w.leaf("Summary", u8::from(t.sched.is_summary));
    w.leaf("Critical", u8::from(t.sched.critical));
    if t.fixed_cost != 0.0 {
        w.leaf("FixedCost", codes::money_text(t.fixed_cost));
    }
    w.leaf("PercentComplete", t.percent_complete);
    w.leaf("Cost", codes::money_text(t.sched.cost));
    if let Some(v) = t.actual_start {
        w.leaf("ActualStart", codes::datetime_text(v));
    }
    if let Some(v) = t.actual_finish {
        w.leaf("ActualFinish", codes::datetime_text(v));
    }
    let (done, left) = t.duration_progress();
    w.leaf("ActualDuration", codes::duration_text(done));
    w.leaf("ActualWork", codes::duration_text(t.sched.actual_work));
    w.leaf("RemainingDuration", codes::duration_text(left));
    w.leaf("ConstraintType", codes::constraint_code(t.constraint.kind));
    w.leaf("CalendarUID", t.calendar.map_or(-1, |c| i64::from(c.0)));
    if let Some(d) = t.constraint.date.filter(|_| t.constraint.kind.needs_date()) {
        w.leaf("ConstraintDate", codes::datetime_text(d));
    }
    if let Some(d) = t.deadline {
        w.leaf("Deadline", codes::datetime_text(d));
    }
    if t.leveling_delay > 0 {
        let (value, format) = leveling_delay(t.leveling_delay, s.time.minutes_per_day);
        w.leaf("LevelingDelay", value);
        w.leaf("LevelingDelayFormat", format);
    }
    w.leaf("IgnoreResourceCalendar", u8::from(t.ignore_resource_calendars));
    if !t.notes.is_empty() {
        w.leaf("Notes", &t.notes);
    }
    if !t.hyperlink.is_empty() {
        w.leaf("Hyperlink", &t.hyperlink);
    }
    if !t.hyperlink_address.is_empty() {
        w.leaf("HyperlinkAddress", &t.hyperlink_address);
    }
    for d in &t.predecessors {
        let TaskRef::Local(pred) = d.predecessor else {
            note("links to tasks in other projects were left out");
            continue;
        };
        w.open("PredecessorLink");
        w.leaf("PredecessorUID", pred.0);
        w.leaf("Type", codes::link_type_code(d.kind));
        w.leaf("CrossProject", 0);
        // LinkLag is in tenths of a minute (a percent lag in tenths of a percent).
        let (lag, format) = match d.lag {
            Lag::None => (0, codes::format_code(s.duration_unit, false, false)),
            Lag::Working(m) => (m.saturating_mul(10), codes::format_code(best_unit(m, &s.time), false, false)),
            Lag::Elapsed(m) => (m.saturating_mul(10), codes::format_code(best_unit(m, &s.time), true, false)),
            Lag::Percent(pc) => (i64::from(pc).saturating_mul(10), 19),
        };
        w.leaf("LinkLag", lag);
        w.leaf("LagFormat", format);
        w.close("PredecessorLink");
    }
    // A milestone is reached when its member tasks finish: links from each member to it.
    for m in &t.members {
        let TaskRef::Local(member) = *m else {
            note("links to tasks in other projects were left out");
            continue;
        };
        if member == t.id || t.predecessors.iter().any(|d| d.predecessor == TaskRef::Local(member)) {
            continue;
        }
        w.open("PredecessorLink");
        w.leaf("PredecessorUID", member.0);
        w.leaf("Type", codes::link_type_code(LinkType::FS));
        w.leaf("CrossProject", 0);
        w.leaf("LinkLag", 0);
        w.leaf("LagFormat", codes::format_code(s.duration_unit, false, false));
        w.close("PredecessorLink");
    }
    for (field, value) in &t.custom {
        let Some((fid, kind)) = slots.get(field) else { continue };
        let text = match value {
            CustomValue::Text(s) => s.clone(),
            CustomValue::Number(n) if *kind == CustomFieldKind::Cost => codes::money_text(*n),
            CustomValue::Number(n) => n.to_string(),
            CustomValue::Date(d) => codes::datetime_text(*d),
            CustomValue::Duration(m) => codes::duration_text(*m),
            CustomValue::Flag(b) => u8::from(*b).to_string(),
        };
        w.open("ExtendedAttribute");
        w.leaf("FieldID", fid);
        w.leaf("Value", text);
        if *kind == CustomFieldKind::Duration {
            w.leaf("DurationFormat", codes::format_code(s.duration_unit, false, false));
        }
        w.close("ExtendedAttribute");
    }
    for (field, value) in chain_values(p, t, chain_out) {
        let Some(fid) = chain_out.slots.get(&field) else { continue };
        w.open("ExtendedAttribute");
        w.leaf("FieldID", fid);
        w.leaf("Value", value);
        if field.kind() == CustomFieldKind::Duration {
            w.leaf("DurationFormat", codes::format_code(s.duration_unit, false, false));
        }
        w.close("ExtendedAttribute");
    }
    for (n, i) in &t.interim {
        let Some((start_id, finish_id)) = codes::interim_ids(*n) else { continue };
        for (fid, v) in [(start_id, i.start), (finish_id, i.finish)] {
            w.open("ExtendedAttribute");
            w.leaf("FieldID", fid);
            w.leaf("Value", codes::datetime_text(v));
            w.close("ExtendedAttribute");
        }
    }
    let baselines = t.baseline.iter().map(|b| (0u8, b)).chain(t.baselines.iter().map(|(n, b)| (*n, b)));
    for (n, b) in baselines {
        w.open("Baseline");
        w.leaf("Number", n);
        w.leaf("Interim", 0);
        w.leaf("Start", codes::datetime_text(b.start));
        w.leaf("Finish", codes::datetime_text(b.finish));
        w.leaf("Duration", codes::duration_text(b.duration));
        w.leaf("DurationFormat", codes::format_code(s.duration_unit, false, false));
        w.leaf("Work", codes::duration_text(b.work));
        w.leaf("Cost", codes::money_text(b.cost));
        w.close("Baseline");
    }
    w.close("Task");
}

/// Which Critical Chain fields the plan needs, each given a slot (the one the file had, when
/// writing back into it) and a definition in `defs`.
fn chain_fields<'a>(
    p: &'a Project,
    numbering: &Numbering,
    used: &mut HashMap<CustomFieldKind, usize>,
    taken: &mut HashSet<u32>,
    defs: &mut Vec<(u32, Slot, String, &'a [String])>,
    note: &mut impl FnMut(&'static str),
) -> ChainOut {
    let mode = p.ccpm.as_ref();
    let on_chain: HashSet<TaskId> = mode.map(|c| c.critical_chain.iter().copied().collect()).unwrap_or_default();
    // The settings go on the first buffer row, or the critical chain's first task in the plan.
    let settings_task = mode.and_then(|_| {
        p.tasks.iter().find(|t| t.buffer.is_some()).or_else(|| p.tasks.iter().find(|t| on_chain.contains(&t.id))).map(|t| t.id)
    });
    let settings = mode.zip(settings_task).map(|(c, id)| (id, chain::settings_text(&c.settings)));
    let needed = |f: ChainField| match f {
        ChainField::Focused => p.tasks.iter().any(|t| t.buffer.is_none() && t.focused_duration.is_some()),
        ChainField::Safe => p.tasks.iter().any(|t| t.buffer.is_none() && t.safe_duration.is_some()),
        ChainField::Buffer => mode.is_some() && p.tasks.iter().any(|t| t.buffer.is_some()),
        ChainField::OnChain => !on_chain.is_empty(),
        ChainField::PlannedStart | ChainField::PlannedSize => {
            mode.is_some() && p.tasks.iter().any(|t| t.buffer.as_ref().is_some_and(|b| b.planned_start.is_some()))
        }
        ChainField::Settings => settings.is_some(),
        ChainField::Before => mode.is_some_and(|c| c.saved.iter().any(|s| s.duration != s.set_duration)),
    };
    let mut slots = HashMap::new();
    for f in ChainField::ALL.into_iter().filter(|f| needed(*f)) {
        let kept = numbering.chain.get(&f).and_then(|fid| codes::slot_of(*fid).filter(|s| s.kind == f.kind()).map(|s| (*fid, s)));
        match kept.or_else(|| free_slot(f.kind(), used, taken)) {
            Some((fid, slot)) => {
                slots.insert(f, fid);
                defs.push((fid, slot, f.name().to_string(), &[]));
            }
            None => note("a Critical Chain field was left out: Microsoft Project has no more custom fields of its kind"),
        }
    }
    ChainOut { slots, on_chain, settings }
}

/// A task's Critical Chain values, as the file holds them.
fn chain_values(p: &Project, t: &Task, out: &ChainOut) -> Vec<(ChainField, String)> {
    let mut v = Vec::new();
    if t.buffer.is_none() {
        if let Some(m) = t.focused_duration {
            v.push((ChainField::Focused, codes::duration_text(m)));
        }
        if let Some(m) = t.safe_duration {
            v.push((ChainField::Safe, codes::duration_text(m)));
        }
    }
    if let Some(b) = t.buffer.as_ref().filter(|_| p.ccpm.is_some()) {
        v.push((ChainField::Buffer, b.kind.label().to_string()));
        if let Some(start) = b.planned_start {
            v.push((ChainField::PlannedStart, codes::datetime_text(start)));
            v.push((ChainField::PlannedSize, codes::duration_text(b.planned_size)));
        }
    }
    if out.on_chain.contains(&t.id) {
        v.push((ChainField::OnChain, "1".to_string()));
    }
    if let Some((_, text)) = out.settings.as_ref().filter(|(id, _)| *id == t.id) {
        v.push((ChainField::Settings, text.clone()));
    }
    // What turning the mode off would put back (a duration changed since stays).
    if let Some(s) = p.ccpm.as_ref().and_then(|c| c.saved.iter().find(|s| s.task == t.id))
        && s.duration != s.set_duration
        && t.duration == s.set_duration
    {
        v.push((ChainField::Before, codes::duration_text(s.duration)));
    }
    v
}
