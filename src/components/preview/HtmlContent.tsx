import { useMemo } from "react";
import { invoke } from "@tauri-apps/api/core";
import { sanitizeRichTextHtml } from "../../lib/rich-text";

/** Untrusted HTML, cleaned up and adapted to the theme. */
export function HtmlContent({ html, className }: { html: string; className: string }) {
  const theme = document.documentElement.dataset.theme === "light" ? "light" : "dark";
  const cleaned = useMemo(() => sanitizeRichTextHtml(html, theme), [html, theme]);

  // The preview is an app window: following a link here would replace the app with a
  // web page. Relative links and anchors lead nowhere, so they do nothing.
  const handleClick = (event: React.MouseEvent) => {
    const link = (event.target as Element).closest("a");
    if (!link) return;
    event.preventDefault();
    const url = link.getAttribute("href") ?? "";
    if (/^https?:\/\//i.test(url)) {
      invoke("open_url", { url }).catch((e) => console.error("Failed to open URL:", e));
    }
  };

  return (
    <div
      className={`text-sm text-foreground ${className}`}
      onClick={handleClick}
      dangerouslySetInnerHTML={{ __html: cleaned }}
    />
  );
}
