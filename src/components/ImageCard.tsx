import { NoteTitle } from "./NoteTitle";
import { useTranslation } from "react-i18next";
import type { ClipboardItem } from "../lib/types";
import { relativeTime, formatSize } from "../lib/time";
import { createPressActionHandlers } from "../lib/press-action";
import { ImageIcon } from "lucide-react";
import { useThumbnail } from "../hooks/useThumbnail";
import { getCardSurfaceClassName } from "../lib/panel-style";

interface ImageCardProps {
  item: ClipboardItem;
  selected: boolean;
  onClick: () => void;
}

export function ImageCard({ item, selected, onClick }: ImageCardProps) {
  const { t } = useTranslation();
  const pressHandlers = createPressActionHandlers<HTMLDivElement>(onClick, {
    enableKeyboardHandler: true,
  });
  const thumbnailUrl = useThumbnail(item.id, item);

  return (
    <div
      role="button"
      tabIndex={0}
      {...pressHandlers}
      className={getCardSurfaceClassName(selected)}
    >
      <div className="flex items-center gap-1.5 text-muted-foreground min-h-6 pr-[84px]">
        <ImageIcon size={13} />
        <span className="text-sm">{t("card.image")}</span>
        <span className="text-sm ml-auto">{formatSize(item.content_size)}</span>
      </div>
      <NoteTitle title={item.note_title} />
      <div className="flex items-center justify-center rounded-md bg-inset overflow-hidden flex-1 min-h-0">
        {thumbnailUrl ? (
          <img
            src={thumbnailUrl}
            alt={t("card.clipboardImage")}
            className="max-w-full max-h-full object-contain"
          />
        ) : (
          <ImageIcon size={32} className="text-muted-foreground/40" />
        )}
      </div>
      <div className="flex items-center justify-end text-sm text-muted-foreground mt-auto pt-1.5">
        <span>{relativeTime(item.updated_at)}</span>
      </div>
    </div>
  );
}
