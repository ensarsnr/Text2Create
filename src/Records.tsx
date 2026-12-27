// Building blocks for showing project records: technical details that
// are hidden until the user opens them, and empty states.

import { useId, useState, type ReactNode } from "react";
import type { ProvenanceRecord } from "./api";
import { DateText } from "./DateText";
import { Icon, type IconName } from "./icons";
import { activityLabel, actorLabel, findProvenance } from "./labels";

export function EmptyState({
  icon,
  title,
  children,
}: {
  icon: IconName;
  title: string;
  children: ReactNode;
}) {
  return (
    <div className="empty-state">
      <Icon name={icon} className="empty-icon" />
      <p className="empty-title">{title}</p>
      <div className="empty-text muted">{children}</div>
    </div>
  );
}

/** Technical details of a record, hidden until the user opens them. */
export function Details({ children }: { children: ReactNode }) {
  const [open, setOpen] = useState(false);
  const id = useId();
  return (
    <div className="details">
      <button
        type="button"
        className="link"
        aria-expanded={open}
        aria-controls={id}
        onClick={() => setOpen(!open)}
      >
        {open ? "Hide technical details" : "Show technical details"}
      </button>
      {open && (
        <dl id={id} className="details-list">
          {children}
        </dl>
      )}
    </div>
  );
}

export function Detail({ term, mono, children }: { term: string; mono?: boolean; children: ReactNode }) {
  return (
    <div className="detail">
      <dt>{term}</dt>
      <dd className={mono ? "mono" : undefined}>{children}</dd>
    </div>
  );
}

export function ProvenanceDetail({
  term,
  records,
  id,
}: {
  term: string;
  records: ProvenanceRecord[];
  id: string;
}) {
  const record = findProvenance(records, id);
  return (
    <Detail term={term}>
      {record ? (
        <>
          {actorLabel(record.actor)}, {activityLabel(record.activity)},{" "}
          <DateText iso={record.at} />
          <br />
          <span className="mono">{id}</span>
        </>
      ) : (
        <>
          Record not found <span className="mono">{id}</span>
        </>
      )}
    </Detail>
  );
}
