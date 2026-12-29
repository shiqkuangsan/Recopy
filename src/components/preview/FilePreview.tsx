import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useThumbnail } from "../../hooks/useThumbnail";
import { assetUrl } from "../../lib/asset-url";
import { formatSize } from "../../lib/time";
import type { FilePreview as FileData, ItemDetail } from "../../lib/types";
import { FileKindIcon } from "../FileKindIcon";
import { EntryList } from "./EntryList";
import { ImagePreview, SystemPicture } from "./ImagePreview";
import { ReadableCard } from "./ReadableCard";
import { CodePreview, MarkdownPreview, TablePreview } from "./TextPreview";

/** A file in whatever form the backend chose for it. Mounted anew for every opening. */
export function FilePreview({ detail, closing }: { detail: ItemDetail; closing: boolean }) {
  const { t } = useTranslation();
  const { file, id } = detail;
  const info = <FileInfo detail={detail} />;

  if (!file) return info;
  if (file.path) {
    switch (file.mode) {
      case "image":
        return <ImagePreview itemId={id} path={file.path} revision={detail.revision} />;
      case "video":
      case "audio":
        return <Media file={file} detail={detail} closing={closing} info={info} />;
      case "pdf":
        return (
          <iframe
            src={assetUrl(file.path, detail.revision)}
            title={detail.file_name}
            // Keys typed into the viewer never reach us; Space and Esc must close again.
            onMouseLeave={(event) => event.currentTarget.blur()}
            className="h-full w-full rounded-md border-0 bg-white"
          />
        );
      case "page":
        return <SystemPicture itemId={id} fallback={info} />;
    }
  }
  if (file.entries) return <EntryList entries={file.entries} />;
  if (file.text) {
    return (
      <ReadableCard itemId={id}>
        {file.mode === "markdown" ? (
          <MarkdownPreview text={file.text.content} />
        ) : file.mode === "table" ? (
          <TablePreview text={file.text.content} />
        ) : (
          <CodePreview text={file.text.content} name={detail.file_name ?? ""} />
        )}
        {file.text.truncated && (
          <p className="mt-3 text-xs text-muted-foreground">{t("preview.truncated")}</p>
        )}
      </ReadableCard>
    );
  }
  return info;
}

function Media({
  file,
  detail,
  closing,
  info,
}: {
  file: FileData;
  detail: ItemDetail;
  closing: boolean;
  info: React.ReactNode;
}) {
  const [failed, setFailed] = useState(false);
  const mediaRef = useRef<HTMLMediaElement>(null);
  const src = assetUrl(file.path!, detail.revision);
  // Many videos open on a black frame; the system picks a telling one.
  const poster = useThumbnail(file.mode === "video" ? detail.id : null);

  useEffect(() => {
    if (closing) mediaRef.current?.pause();
  }, [closing]);

  if (file.mode === "audio") {
    if (failed) return info;
    return (
      <div className="flex h-full flex-col items-center justify-center gap-5 px-4">
        <FileKindIcon kind="audio" size={40} className="text-muted-foreground" />
        <audio
          ref={mediaRef as React.RefObject<HTMLAudioElement>}
          src={src}
          controls
          className="w-full"
          onError={() => setFailed(true)}
        />
      </div>
    );
  }
  // MKV, AVI and codecs the WebView lacks still have a still frame.
  if (failed) return <SystemPicture itemId={detail.id} fallback={info} />;
  return (
    <video
      ref={mediaRef as React.RefObject<HTMLVideoElement>}
      src={src}
      poster={poster ?? undefined}
      controls
      preload="metadata"
      className="h-full w-full rounded-md bg-black/80"
      onError={() => setFailed(true)}
    />
  );
}

/** Name, size and location, for files that cannot be shown or no longer exist. */
function FileInfo({ detail }: { detail: ItemDetail }) {
  const { t } = useTranslation();
  const missing = detail.file?.missing ?? false;
  const kind = detail.file?.kind;
  const thumbnail = useThumbnail(missing ? detail.id : null);

  return (
    <div className="flex h-full flex-col items-center justify-center gap-4 px-4">
      {thumbnail ? (
        <img src={thumbnail} alt="" className="min-h-0 max-w-full rounded-md object-contain" />
      ) : (
        <div className="flex size-20 shrink-0 items-center justify-center rounded-2xl bg-overlay">
          <FileKindIcon kind={kind} size={40} className="text-muted-foreground" />
        </div>
      )}
      <div className="w-full shrink-0 space-y-1 text-center select-text">
        <p className="truncate text-base font-medium text-foreground">
          {detail.file_name || t("card.unknownFile")}
        </p>
        {missing ? (
          <p className="text-sm text-warning">{t("card.sourceMissing")}</p>
        ) : (
          detail.content_size > 0 && (
            <p className="text-sm text-muted-foreground">{formatSize(detail.content_size)}</p>
          )
        )}
        {detail.file_path && (
          <p className="text-xs break-all text-muted-foreground">{detail.file_path}</p>
        )}
      </div>
    </div>
  );
}
