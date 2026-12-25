import type { ReactNode } from "react";
import { Icon, type IconName } from "./icons";

/**
 * The application frame: a sidebar for navigation and the main content.
 * On narrow windows the sidebar becomes a bar above the content.
 */
export function AppShell({ sidebar, children }: { sidebar: ReactNode; children: ReactNode }) {
  return (
    <div className="shell">
      <aside className="sidebar">
        <span className="brand">
          <span className="brand-mark" aria-hidden="true">
            T2C
          </span>
          Text2Create
        </span>
        {sidebar}
      </aside>
      <main className="content">{children}</main>
    </div>
  );
}

/** A navigation list of the sidebar. */
export function Nav({ label, children }: { label: string; children: ReactNode }) {
  return (
    <nav className="nav" aria-label={label}>
      <ul>{children}</ul>
    </nav>
  );
}

/** A navigation entry; the current one is marked for assistive technology. */
export function NavItem({
  icon,
  label,
  current = false,
  badge,
  attention = false,
  disabled = false,
  onSelect,
}: {
  icon: IconName;
  label: string;
  current?: boolean;
  /** A count shown after the label. */
  badge?: number;
  /** Marks the entry as needing the user's attention. */
  attention?: boolean;
  disabled?: boolean;
  onSelect: () => void;
}) {
  return (
    <li>
      <button
        type="button"
        className="nav-item"
        aria-current={current ? "page" : undefined}
        disabled={disabled}
        onClick={onSelect}
      >
        <Icon name={icon} />
        <span className="nav-label">{label}</span>
        {attention && <span className="nav-attention" title="Needs your attention" />}
        {badge !== undefined && <span className="nav-badge">{badge}</span>}
      </button>
    </li>
  );
}

/** The heading of a screen, with an optional eyebrow, description, and actions. */
export function PageHeader({
  eyebrow,
  title,
  children,
  actions,
}: {
  eyebrow?: ReactNode;
  title: string;
  children?: ReactNode;
  actions?: ReactNode;
}) {
  return (
    <header className="page-header">
      <div className="page-header-text">
        {eyebrow && <p className="eyebrow">{eyebrow}</p>}
        <h1>{title}</h1>
        {children}
      </div>
      {actions && <div className="page-header-actions">{actions}</div>}
    </header>
  );
}

/** The first letter of a name, for its avatar. */
function initial(name: string): string {
  return Array.from(name)[0]?.toUpperCase() ?? "?";
}

/** One of six avatar colors, chosen from the project identifier. */
function avatarColor(id: string): number {
  let hash = 0;
  for (const character of id) hash = (hash * 31 + character.charCodeAt(0)) % 6;
  return hash;
}

/** A colored square with the first letter of a project's name. */
export function Avatar({ id, name, size = "medium" }: { id: string; name: string; size?: "medium" | "large" }) {
  return (
    <span className={`avatar avatar-${avatarColor(id)} avatar-${size}`} aria-hidden="true">
      {initial(name)}
    </span>
  );
}
