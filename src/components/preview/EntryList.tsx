import { useTranslation } from "react-i18next";
import { formatSize } from "../../lib/time";
import type { FilePreview } from "../../lib/types";
import { FileKindIcon } from "../FileKindIcon";

/** Files copied together, or the content of a folder or archive. */
export function EntryList({ entries }: { entries: NonNullable<FilePreview["entries"]> }) {
  const { t } = useTranslation();
  const { items, total } = entries;
  const hidden = total === null ? null : total - items.length;

  return (
    <div className="h-full overflow-y-auto rounded-xl glass:rounded-[16px] bg-preview-surface px-3 py-2">
      {total === 0 && (
        <p className="py-8 text-center text-sm text-muted-foreground">{t("preview.emptyFolder")}</p>
      )}
      <ul>
        {items.map((entry, index) => (
          <li key={index} className="flex h-[30px] items-center gap-2.5 text-sm">
            <FileKindIcon
              kind={entry.kind}
              size={15}
              className={`shrink-0 ${entry.kind === "folder" ? "text-primary" : "text-muted-foreground"}`}
            />
            <span
              title={entry.name}
              className={`truncate ${entry.missing ? "text-muted-foreground line-through" : "text-foreground"}`}
            >
              {entry.name}
            </span>
            <span
              className={`ml-auto shrink-0 text-xs tabular-nums ${entry.missing ? "text-warning" : "text-muted-foreground"}`}
            >
              {entry.missing
                ? t("card.sourceMissing")
                : entry.size !== null && formatSize(entry.size)}
            </span>
          </li>
        ))}
      </ul>
      {hidden !== 0 && (
        <p className="py-2 text-xs text-muted-foreground">
          {hidden === null ? t("preview.moreUnknown") : t("preview.moreEntries", { count: hidden })}
        </p>
      )}
    </div>
  );
}
