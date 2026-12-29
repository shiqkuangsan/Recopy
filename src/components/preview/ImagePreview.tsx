import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { ImageIcon } from "lucide-react";
import { useTranslation } from "react-i18next";
import { assetUrl } from "../../lib/asset-url";
import { toThumbnailBytes, useThumbnail } from "../../hooks/useThumbnail";

/** An image the WebView can show itself; the system draws the rest. */
export function ImagePreview({
  itemId,
  path,
  revision,
}: {
  itemId: string;
  path?: string;
  revision?: number;
}) {
  const [state, setState] = useState<"loading" | "loaded" | "failed">("loading");
  // A large original takes 100ms+ to read and decode; its thumbnail is there at once.
  const placeholder = useThumbnail(path && state === "loading" ? itemId : null);

  if (!path || state === "failed") return <SystemPicture itemId={itemId} />;
  return (
    <div className="relative w-full h-full">
      {placeholder && state === "loading" && <Picture src={placeholder} placeholder />}
      <Picture
        src={assetUrl(path, revision)}
        onLoad={() => setState("loaded")}
        onError={() => setState("failed")}
      />
    </div>
  );
}

function Picture({
  src,
  placeholder,
  ...handlers
}: {
  src: string;
  placeholder?: boolean;
  onLoad?: () => void;
  onError?: () => void;
}) {
  return (
    <img
      src={src}
      alt={placeholder ? "" : "Preview"}
      aria-hidden={placeholder}
      className={`${placeholder ? "absolute inset-0" : "relative"} w-full h-full object-contain rounded-md`}
      {...handlers}
    />
  );
}

/** The file as the operating system draws it, for formats the WebView cannot show. */
export function SystemPicture({
  itemId,
  fallback,
}: {
  itemId: string;
  fallback?: React.ReactNode;
}) {
  const { t } = useTranslation();
  const [url, setUrl] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  const placeholder = useThumbnail(itemId);

  useEffect(() => {
    let cancelled = false;
    let objectUrl: string | undefined;
    invoke<Parameters<typeof toThumbnailBytes>[0]>("get_preview_picture", { id: itemId })
      .then((data) => {
        if (cancelled) return;
        const bytes = toThumbnailBytes(data);
        if (!bytes) return setFailed(true);
        objectUrl = URL.createObjectURL(new Blob([bytes], { type: "image/png" }));
        setUrl(objectUrl);
      })
      .catch((e) => {
        console.error("Failed to load preview picture:", e);
        if (!cancelled) setFailed(true);
      });
    return () => {
      cancelled = true;
      if (objectUrl) URL.revokeObjectURL(objectUrl);
    };
  }, [itemId]);

  const picture = url ?? placeholder;
  if (picture) return <Picture src={picture} />;
  if (!failed) return null;
  return (
    fallback ?? (
      <div className="flex flex-col items-center justify-center w-full h-full gap-2 text-muted-foreground">
        <ImageIcon size={48} />
        <span className="text-sm">{t("preview.imageUnavailable")}</span>
      </div>
    )
  );
}
