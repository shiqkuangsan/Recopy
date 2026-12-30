import { NoteTitle } from "./NoteTitle";
import { useTranslation } from "react-i18next";
import type { ClipboardItem } from "../lib/types";
import { relativeTime, formatSize } from "../lib/time";
import { createPressActionHandlers } from "../lib/press-action";
import { useFileStatus } from "../hooks/useFileStatus";
import { useThumbnail } from "../hooks/useThumbnail";
import { getCardSurfaceClassName } from "../lib/panel-style";
import { FileKindIcon } from "./FileKindIcon";

interface FileCardProps {
  item: ClipboardItem;
  selected: boolean;
  onClick: () => void;
}

/** Kinds that have nothing to show beyond their icon. */
const WITHOUT_THUMBNAIL = new Set(["", "text", "folder", "archive"]);

export function FileCard({ item, selected, onClick }: FileCardProps) {
  const { t } = useTranslation();
  const pressHandlers = createPressActionHandlers<HTMLDivElement>(onClick, {
    enableKeyboardHandler: true,
  });
  const kind = item.file_kind ?? "";
  const count = item.file_count ?? 1;
  const fileName = item.file_name || item.file_path || t("card.unknownFile");
  const extension =
    kind === "folder" || count > 1 ? "" : (/[^.]\.([^./\\]+)$/.exec(fileName)?.[1] ?? "");
  const label =
    count > 1
      ? t("card.fileCount", { count })
      : kind && kind !== "multiple"
        ? t(`fileKind.${kind}`)
        : t("card.file");

  const thumbnailUrl = useThumbnail(WITHOUT_THUMBNAIL.has(kind) ? null : item.id, item);
  const status = useFileStatus(item);
  const missing =
    !status || status.missing === 0
      ? null
      : status.missing < status.total
        ? t("card.partlyMissing", { missing: status.missing })
        : t("card.sourceMissing");
  // Folders and app bundles have no size of their own.
  const size = item.content_size ? formatSize(item.content_size) : "";

  return (
    <div
      role="button"
      tabIndex={0}
      {...pressHandlers}
      className={getCardSurfaceClassName(selected)}
    >
      <div className="flex items-center gap-1.5 text-muted-foreground min-h-6 pr-[84px]">
        <FileKindIcon kind={kind} size={13} className="shrink-0" />
        <span className="text-sm truncate">{label}</span>
        {thumbnailUrl && <span className="text-sm ml-auto shrink-0">{size}</span>}
      </div>
      <NoteTitle title={item.note_title} />
      {thumbnailUrl ? (
        <>
          <div className="flex items-center justify-center rounded-md bg-inset overflow-hidden flex-1 min-h-0">
            <img
              src={thumbnailUrl}
              alt={fileName}
              className={`max-w-full max-h-full object-contain ${missing ? "opacity-60" : ""}`}
            />
          </div>
          <div className="text-sm text-muted-foreground truncate" title={fileName}>
            {fileName}
          </div>
        </>
      ) : (
        <div className="flex items-center gap-3 py-2">
          <FileKindIcon
            kind={kind}
            size={28}
            className={`shrink-0 ${missing ? "text-muted-foreground" : "text-primary"}`}
          />
          <div className="min-w-0">
            <p className="text-sm text-foreground truncate" title={item.plain_text || fileName}>
              {fileName}
            </p>
            <p className="text-sm text-muted-foreground truncate">
              {[size, extension && `.${extension.toLowerCase()}`].filter(Boolean).join(" \u00B7 ")}
            </p>
          </div>
        </div>
      )}
      <div className="flex items-center justify-end gap-2 text-sm text-muted-foreground mt-auto pt-1.5">
        {missing && <span className="mr-auto truncate text-warning">{missing}</span>}
        <span className="shrink-0">{relativeTime(item.updated_at)}</span>
      </div>
    </div>
  );
}
