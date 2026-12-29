import { useEffect, useMemo, useState } from "react";
import { Marked } from "marked";
import { useTranslation } from "react-i18next";
import { parseDelimited } from "../../lib/delimited";
import { HtmlContent } from "./HtmlContent";
import { PlainTextPreview } from "./ReadableCard";

/** Coloring blocks the page; beyond this, plain text at once beats colors later. */
const MAX_HIGHLIGHT_LENGTH = 100_000;
const MAX_ROWS = 500;

export function CodePreview({ text, name }: { text: string; name: string }) {
  const [html, setHtml] = useState<string | null>(null);

  useEffect(() => {
    if (text.length > MAX_HIGHLIGHT_LENGTH) return;
    let cancelled = false;
    // Loaded with the first text file: most previews never need it.
    import("../../lib/highlight")
      .then(({ highlight }) => {
        if (!cancelled) setHtml(highlight(text, name));
      })
      .catch((e) => console.error("Failed to load syntax highlighting:", e));
    return () => {
      cancelled = true;
    };
  }, [text, name]);

  if (html === null) return <PlainTextPreview text={text} />;
  return (
    <pre
      className="font-mono text-sm leading-relaxed break-words whitespace-pre-wrap text-foreground"
      dangerouslySetInnerHTML={{ __html: html }}
    />
  );
}

const markdown = new Marked({
  gfm: true,
  renderer: {
    // Relative images cannot be found from here, and remote ones would tell their server
    // that the file was looked at.
    image: ({ text }) => (text ? `<em>${escapeHtml(text)}</em>` : ""),
  },
});

function escapeHtml(text: string) {
  return text.replace(/[&<>"]/g, (c) => `&#${c.charCodeAt(0)};`);
}

export function MarkdownPreview({ text }: { text: string }) {
  const html = useMemo(() => markdown.parse(text, { async: false }), [text]);
  return <HtmlContent html={html} className="markdown" />;
}

/** `truncated`: the text itself was cut, which the caller already says. */
export function TablePreview({ text, truncated }: { text: string; truncated: boolean }) {
  // One more than is shown tells whether there are more.
  const [header = [], ...parsed] = useMemo(() => parseDelimited(text, MAX_ROWS + 2), [text]);
  const rows = parsed.slice(0, MAX_ROWS);
  const width = Math.max(header.length, ...rows.map((row) => row.length));
  const columns = Array.from({ length: width }, (_, column) => column);
  const cell = "max-w-80 truncate border-b border-surface-border px-2.5 py-1.5 text-left";

  return (
    <>
      <table className="min-w-full border-collapse text-sm text-foreground">
        <thead>
          <tr>
            {columns.map((column) => (
              <th key={column} title={header[column]} className={`${cell} font-medium`}>
                {header[column]}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {rows.map((row, index) => (
            <tr key={index}>
              {columns.map((column) => (
                <td key={column} title={row[column]} className={cell}>
                  {row[column]}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
      {parsed.length > MAX_ROWS && !truncated && <TruncationNotice />}
    </>
  );
}

export function TruncationNotice() {
  const { t } = useTranslation();
  return <p className="mt-3 text-xs text-muted-foreground">{t("preview.truncated")}</p>;
}
