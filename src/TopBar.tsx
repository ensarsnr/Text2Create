import type { ReactNode } from "react";

/** The application bar shown above every screen, with optional actions. */
export function TopBar({ children }: { children?: ReactNode }) {
  return (
    <div className="top-bar">
      <div className="top-bar-inner">
        <span className="brand">
          <span className="brand-mark" aria-hidden="true">
            T2C
          </span>
          Text2Create
        </span>
        {children}
      </div>
    </div>
  );
}
