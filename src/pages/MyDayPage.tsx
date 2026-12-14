import { clsx } from "clsx";
import {
  ChevronDown, Clock, ExternalLink, PhoneIncoming, PhoneOutgoing, RefreshCw, Timer,
} from "lucide-react";
import { memo, useState } from "react";
import { useMyDay } from "../hooks/useMyDay";
import { useAccountStore } from "../store/accountStore";
import { useAppStore } from "../store/appStore";
import type { MyDayRange, MyDaySummary, TimeFormat } from "../types";
import { notesApi } from "../utils/api";
import { formatHistoryTime } from "../utils/historyPresentation";
import {
  callMetrics, dateRange, elapsed, onlineActivity, sessionTime, shortDate,
} from "../utils/myDay";

const periods: [MyDayRange, string][] = [
  ["today", "Today"], ["yesterday", "Yesterday"], ["last7", "7 days"], ["last30", "30 days"],
];
const sections = ["Overview", "Calls", "Reminders"] as const;
type Section = typeof sections[number];
const focus = "focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary-400";
const card = "rounded-xl border border-white/10 bg-white/[0.03]";

export function MyDayPage() {
  const accounts = useAccountStore(state => state.accounts);
  const [account, setAccount] = useState("");
  const [range, setRange] = useState<MyDayRange>("today");
  const [section, setSection] = useState<Section>("Overview");
  // This is a history filter. It must never change the dialer's active account.
  const accountId = accounts.some(item => item.id === account) ? account : null;

  return (
    <div className="h-full overflow-y-auto px-3 py-1.5 sm:px-5 sm:py-4">
      <div className="responsive-list text-xs text-surface-300">
        <header className="mb-1.5 flex items-center justify-between gap-3">
          <h1 className="shrink-0 text-base font-semibold tracking-tight text-white">My Day</h1>
          <select
            aria-label="SIP account"
            title={accounts.find(item => item.id === accountId)?.label || "All accounts"}
            className={clsx(focus, "min-w-0 max-w-[65%] truncate rounded-lg border border-white/10 bg-surface-850 px-2 py-1 text-xs font-medium text-white")}
            value={accountId ?? ""}
            onChange={event => setAccount(event.target.value)}
          >
            <option value="">All accounts</option>
            {accounts.map(item => (
              <option key={item.id} value={item.id}>{item.label.trim() || "Unnamed Account"}</option>
            ))}
          </select>
        </header>
        <div role="group" aria-label="Period" className="grid grid-cols-4 rounded-xl border border-white/10 bg-surface-900/70 p-0.5">
          {periods.map(([value, label]) => (
            <button
              type="button" key={value} aria-pressed={range === value}
              onClick={() => setRange(value)}
              className={clsx(focus, "h-7 rounded-lg text-[11px] transition-colors sm:text-xs",
                range === value ? "bg-primary-500/20 font-semibold text-primary-200" : "text-surface-300 hover:bg-white/5")}
            >
              {label}
            </button>
          ))}
        </div>
        <Activity
          key={`${range}:${accountId ?? ""}`}
          range={range} accountId={accountId} section={section} selectSection={setSection}
        />
      </div>
    </div>
  );
}

function Activity({ range, accountId, section, selectSection }: {
  range: MyDayRange;
  accountId: string | null;
  section: Section;
  selectSection: (section: Section) => void;
}) {
  const { day, now, failed, refresh } = useMyDay(range, accountId);
  const format = useAppStore(state => state.settings?.timeFormat ?? "24h");
  if (failed) {
    return (
      <div role="alert" className={clsx(card, "mt-4 p-5 text-center")}>
        <p>Couldn’t load your activity.</p>
        <button type="button" onClick={refresh} className={clsx(focus, "mt-3 inline-flex items-center gap-2 rounded-lg bg-primary-500/15 px-4 py-2 font-semibold text-primary-200")}>
          <RefreshCw aria-hidden="true" size={13} /> Try again
        </button>
      </div>
    );
  }
  if (!day) return <p role="status" className="py-12 text-center">Loading your activity…</p>;

  return (
    <>
      <div className="my-1 flex flex-wrap justify-between gap-x-2 text-[11px] text-surface-400 sm:my-2">
        <span>{dateRange(day.startMs, day.endMs)}</span>
        <span>{range !== "yesterday" && formatHistoryTime(new Date(now), format) + " · "}Local time</span>
      </div>
      <OnlineTime day={day} now={now} format={format} />
      <div role="group" aria-label="Activity" className="mb-1.5 flex border-b border-white/10">
        {sections.map(name => (
          <button
            key={name} type="button" aria-pressed={name === section} onClick={() => selectSection(name)}
            className={clsx(focus, "flex h-8 grow items-center justify-center gap-1 rounded-t-md border-b-2 text-[11px] font-semibold sm:h-10 sm:text-xs",
              section === name ? "border-primary-400 text-primary-200" : "border-transparent hover:text-white")}
          >
            {name}
            {name === "Reminders" && day.reminders.overdue > 0 && (
              <span aria-label={day.reminders.overdue + " overdue"} className="rounded-md bg-warning-400/15 px-1 text-[10px] text-warning-300">
                {day.reminders.overdue}
              </span>
            )}
          </button>
        ))}
      </div>
      {section === "Overview" && <Overview day={day} format={format} />}
      {section === "Calls" && <Calls day={day} />}
      {section === "Reminders" && <Reminders reminders={day.reminders} format={format} filtered={accountId !== null} />}
    </>
  );
}

function OnlineTime({ day, now, format }: { day: MyDaySummary; now: number; format: TimeFormat }) {
  const [expanded, setExpanded] = useState(false);
  const { totalMs, slots, marker, live } = onlineActivity(day, now);
  const final = day.asOfMs >= day.endMs;
  const multipleDays = day.endMs - day.startMs > 2 * 86_400_000;
  const stamp = (ms: number) => {
    if (!multipleDays && ms === day.endMs && format === "24h") return "24:00:00";
    return (multipleDays ? shortDate(ms) + " " : "") + sessionTime(ms, format);
  };
  const ticks = (multipleDays ? [0, 0.5, 1] : [0, 0.25, 0.5, 0.75, 1]).map(position => {
    const ms = day.startMs + position * (day.endMs - day.startMs);
    if (multipleDays) return shortDate(Math.min(ms, day.endMs - 1));
    if (position === 1 && format === "24h") return "24:00";
    return formatHistoryTime(new Date(ms), format).replace(":00 ", " ");
  });

  return (
    <section aria-label="SIP online time" className="rounded-2xl border border-primary-400/25 bg-gradient-to-br from-primary-500/15 to-primary-500/[0.035] px-3 py-1.5 sm:py-2.5">
      <div className="flex items-center justify-between gap-2">
        <h2 className="flex items-center gap-1.5 font-semibold text-primary-200">
          <Timer aria-hidden="true" size={14} /> SIP online time
        </h2>
        <button
          type="button" disabled={!slots.length} aria-expanded={expanded && !!slots.length}
          onClick={() => setExpanded(!expanded)}
          className={clsx(focus, "-my-1.5 -mr-1.5 flex min-h-7 items-center gap-1 rounded-lg px-1.5 text-[11px] enabled:hover:bg-white/5")}
        >
          {slots.length} {slots.length === 1 ? "session" : "sessions"}
          {slots.length > 0 && <ChevronDown aria-hidden="true" size={13} className={clsx("transition-transform", expanded && "rotate-180")} />}
        </button>
      </div>
      <div className="my-0.5 flex flex-wrap items-center gap-x-3">
        <span className="text-[28px] font-semibold leading-8 tracking-tight text-white tabular-nums sm:text-[32px] sm:leading-10">
          {elapsed(totalMs / 1000, true)}
        </span>
        <span className={clsx("inline-flex items-center gap-1.5 rounded-full px-2 py-0.5 text-[11px] font-medium",
          live ? "bg-success-400/10 text-success-300" : "bg-white/5")}>
          {live && <span className="h-1.5 w-1.5 rounded-full bg-success-400" />}
          {final ? "Final" : live ? "Live" : "Paused"}
        </span>
      </div>
      <div className="relative mt-1" aria-hidden="true">
        <div className="relative h-1.5 overflow-hidden rounded-full bg-white/10">
          {slots.map((slot, index) => (
            <span key={index} className="absolute inset-y-0 min-w-px rounded-full bg-primary-400"
              style={{ left: slot.left + "%", width: slot.width + "%" }} />
          ))}
        </div>
        {!final && <span className="absolute -top-0.5 h-2.5 w-0.5 -translate-x-1/2 rounded-full bg-white" style={{ left: marker + "%" }} />}
        <div className="mt-1 flex justify-between text-[10px] leading-3 text-surface-400 tabular-nums">
          {ticks.map((label, index) => <span key={index}>{label}</span>)}
        </div>
      </div>
      {expanded && slots.length > 0 && (
        <ol tabIndex={0} aria-label="SIP sessions" className={clsx(focus, "mt-2 max-h-36 divide-y divide-white/5 overflow-y-auto border-t border-white/10 text-[11px] tabular-nums")}>
          {slots.map((slot, index) => (
            <li key={index} className="flex items-center justify-between gap-2 py-1.5">
              <span>{stamp(slot.start)} – {slot.live ? "Now" : stamp(slot.end)}</span>
              <span className="font-semibold text-white">{elapsed((slot.end - slot.start) / 1000, true)}</span>
            </li>
          ))}
        </ol>
      )}
    </section>
  );
}

const Overview = memo(function Overview({ day, format }: { day: MyDaySummary; format: TimeFormat }) {
  const { calls } = day;
  const metrics = callMetrics(calls);
  const tiles = [
    { icon: PhoneIncoming, label: "Inbound answered", value: calls.answered, total: metrics.incoming, color: "text-success-400" },
    { icon: PhoneOutgoing, label: "Outbound connected", value: calls.connected, total: calls.outgoing, color: "text-primary-300" },
    { icon: Clock, label: "Talk time", value: elapsed(calls.talkSecs, true), color: "text-primary-300" },
    { icon: Timer, label: "Avg. talk time", value: metrics.average, color: "text-accent-400" },
  ];

  return (
    <div className="space-y-1.5 sm:space-y-2">
      <dl className="grid grid-cols-2 gap-1.5 sm:gap-2">
        {tiles.map(({ icon: Icon, label, value, total, color }) => (
          <div key={label} className={clsx(card, "px-2.5 py-1.5 sm:p-2.5")}>
            <dt className="flex items-center gap-1 text-[11px] font-medium leading-4 tracking-tight sm:text-xs">
              <Icon aria-hidden="true" size={12} className={clsx("shrink-0", color)} />{label}
            </dt>
            <dd className="flex flex-wrap items-baseline gap-x-1.5 text-lg font-semibold leading-5 tracking-tight text-white tabular-nums sm:mt-1 sm:text-xl">
              {value}
              {total !== undefined && <span className="text-[11px] font-medium text-surface-400">of {total}</span>}
            </dd>
          </div>
        ))}
      </dl>
      <HourlyChart hourly={day.hourly} format={format} />
      <div className={clsx(card, "px-3 py-1.5 text-[11px] sm:py-2.5")}>
        <div className="flex justify-between gap-2 font-semibold text-white">
          <span>Manual answers within 10s</span><span>{metrics.withinTen}</span>
        </div>
        {calls.timedAnswers ? (
          <>
            <div className="my-1 h-1 overflow-hidden rounded-full bg-white/10">
              <div className="h-full rounded-full bg-success-400" style={{ width: metrics.withinTen }} />
            </div>
            <div className="flex flex-wrap justify-between gap-x-2 text-surface-400">
              <span>{calls.withinTenSecs} of {calls.timedAnswers} timed answers</span>
              <span>Median {metrics.median}</span>
            </div>
          </>
        ) : <p className="mt-1 text-surface-400">No timed manual answers yet</p>}
      </div>
    </div>
  );
});

function HourlyChart({ hourly, format }: { hourly: number[]; format: TimeFormat }) {
  const [expanded, setExpanded] = useState(false);
  const peak = Math.max(...hourly);
  if (!peak) return <p className={clsx(card, "p-4 text-center")}>No completed calls in this period.</p>;

  const label = (hour: number) => format === "12h"
    ? `${hour % 12 || 12} ${hour < 12 ? "AM" : "PM"}`
    : String(hour).padStart(2, "0") + ":00";
  const describe = (hour: number) => `${label(hour)} · ${hourly[hour]} ${hourly[hour] === 1 ? "call" : "calls"}`;
  return (
    <figure className={clsx(card, "px-3 py-1.5 sm:py-2.5")}>
      <figcaption className="mb-1 flex flex-wrap items-center justify-between gap-x-2 text-[11px]">
        <button type="button" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}
          className={clsx(focus, "-my-1 flex items-center gap-1 rounded-md py-1 font-semibold text-white")}>
          Calls by hour
          <ChevronDown aria-hidden="true" size={12} className={clsx(expanded && "rotate-180")} />
        </button>
        <span className="text-surface-400">Peak {describe(hourly.indexOf(peak))}</span>
      </figcaption>
      <div aria-hidden="true" className="flex h-8 gap-0.5 sm:h-12 sm:gap-1">
        {hourly.map((count, hour) => (
          <div key={hour} title={describe(hour)} className="flex flex-1 items-end rounded-sm bg-white/5">
            {count > 0 && <div className={clsx("min-h-[2px] w-full rounded-sm", count === peak ? "bg-primary-400" : "bg-primary-400/60")}
              style={{ height: `${100 * count / peak}%` }} />}
          </div>
        ))}
      </div>
      <div aria-hidden="true" className="mt-0.5 grid grid-cols-4 text-[10px] text-surface-400 tabular-nums">
        {[0, 6, 12, 18].map(hour => <span key={hour}>{label(hour)}</span>)}
      </div>
      {expanded && (
        <ul aria-label="Hours with calls" className="mt-1 grid grid-cols-2 gap-x-2 border-t border-white/10 pt-1 text-[11px] tabular-nums">
          {hourly.map((count, hour) => count > 0 && <li key={hour}>{describe(hour)}</li>)}
        </ul>
      )}
    </figure>
  );
}

const Calls = memo(function Calls({ day }: { day: MyDaySummary }) {
  const { calls, previousCalls: prior } = day;
  const current = callMetrics(calls);
  const previous = callMetrics(prior);
  const rows: [string, string | number, string | number][] = [
    ["Inbound answered", calls.answered, prior.answered],
    ["Manual", calls.manualAnswers, prior.manualAnswers],
    ["Automatic", calls.autoAnswers, prior.autoAnswers],
    ["Unknown source", current.unknown, previous.unknown],
    ["Missed", calls.missed, prior.missed],
    ["Declined", calls.declined, prior.declined],
    ["Answer rate", current.answerRate, previous.answerRate],
    ["Outbound attempts", calls.outgoing, prior.outgoing],
    ["Outbound connected", calls.connected, prior.connected],
    ["Outbound success", current.successRate, previous.successRate],
    ["Talk time", elapsed(calls.talkSecs, true), elapsed(prior.talkSecs, true)],
    ["Avg. talk time", current.average, previous.average],
    ["Longest call", current.longest, previous.longest],
    ["Timed manual answers", calls.timedAnswers, prior.timedAnswers],
    ["Within 10s", current.withinTen, previous.withinTen],
    ["Median answer time", current.median, previous.median],
  ];
  return (
    <div className="space-y-2">
      <div className={clsx(card, "px-2")}>
        <table className="w-full table-fixed text-right text-[11px] sm:text-xs">
          <caption className="sr-only">Calls compared with the previous full period</caption>
          <thead className="sticky top-0 bg-surface-900">
            <tr className="border-b border-white/10">
              <th scope="col" className="w-[42%] text-left font-medium">Call history</th>
              <th scope="col" className="py-2 text-primary-200">
                {day.asOfMs < day.endMs ? "So far" : "Selected"}
                <span className="block text-[10px] font-normal">{dateRange(day.startMs, day.endMs)}</span>
              </th>
              <th scope="col" className="py-2">
                Previous
                <span className="block text-[10px] font-normal">{dateRange(day.previousStartMs, day.startMs)}</span>
              </th>
            </tr>
          </thead>
          <tbody className="divide-y divide-white/5 tabular-nums">
            {rows.map(([name, value, before]) => (
              <tr key={name}>
                <th scope="row" className="py-1.5 text-left font-normal">{name}</th>
                <td className="font-semibold text-white">{value}</td>
                <td className="text-surface-400">{before}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <p className="px-1 text-[11px] text-surface-400">
        Calls are grouped by local start time. The previous period includes full days.
        Talk time includes hold. Only timed manual answers count toward speed.
      </p>
    </div>
  );
});

function Reminders({ reminders, format, filtered }: {
  reminders: MyDaySummary["reminders"];
  format: TimeFormat;
  filtered: boolean;
}) {
  const [failed, setFailed] = useState(false);
  const [opening, setOpening] = useState(false);
  async function openNotes() {
    if (opening) return;
    setOpening(true);
    setFailed(false);
    try {
      await notesApi.openWindow();
    } catch {
      setFailed(true);
    } finally {
      setOpening(false);
    }
  }
  const next = reminders.nextDueMs;
  const rows = [
    ["Scheduled", reminders.scheduled], ["Completed", reminders.completed],
    ["Overdue", reminders.overdue],
    ["Next reminder", next === null ? "—" : `${shortDate(next)} · ${formatHistoryTime(new Date(next), format)}`],
  ];

  return (
    <div className="space-y-2">
      <dl className={clsx(card, "divide-y divide-white/5 px-3")}>
        {rows.map(([name, value]) => (
          <div key={name} className="flex items-center justify-between gap-2 py-2.5">
            <dt>{name}</dt><dd className="font-semibold text-white tabular-nums">{value}</dd>
          </div>
        ))}
      </dl>
      <p className="px-1 text-[11px] text-surface-400">
        {filtered ? "Only reminders linked to this account are shown." : "Includes reminders without an account."}
        {" "}Totals reflect the current status of reminders due in this period.
      </p>
      <button type="button" disabled={opening} onClick={() => void openNotes()}
        className={clsx(focus, "flex w-full items-center justify-center gap-2 rounded-xl border border-primary-400/25 bg-primary-500/10 py-2.5 font-semibold text-primary-200 enabled:hover:bg-primary-500/20")}>
        <ExternalLink aria-hidden="true" size={13} /> {opening ? "Opening…" : "Open Notes"}
      </button>
      {failed && <p role="alert" className="text-center text-danger-300">Couldn’t open Notes. Try again.</p>}
    </div>
  );
}
