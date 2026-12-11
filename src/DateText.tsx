import { formatDate } from "./labels";

/** A stored timestamp in local time. Shows the stored value if it is not valid. */
export function DateText({ iso }: { iso: string }) {
  return <time dateTime={iso}>{formatDate(iso) ?? iso}</time>;
}
