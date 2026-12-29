import hljs from "highlight.js/lib/common";
import dockerfile from "highlight.js/lib/languages/dockerfile";
import powershell from "highlight.js/lib/languages/powershell";
import dart from "highlight.js/lib/languages/dart";
import scala from "highlight.js/lib/languages/scala";

hljs.registerLanguage("dockerfile", dockerfile);
hljs.registerLanguage("powershell", powershell);
hljs.registerLanguage("dart", dart);
hljs.registerLanguage("scala", scala);
hljs.registerAliases(["vue", "svelte", "astro", "plist"], { languageName: "xml" });
hljs.registerAliases(["env", "conf", "cfg", "properties", "editorconfig"], {
  languageName: "ini",
});
hljs.registerAliases(["zshrc", "bashrc", "fish"], { languageName: "bash" });
hljs.registerAliases(["jsonl", "ndjson", "prettierrc", "eslintrc"], { languageName: "json" });

/** Escaped HTML with highlighting spans, or null when the file name says no language. */
export function highlight(text: string, name: string): string | null {
  const language = name.split(".").pop()?.toLowerCase() ?? "";
  const known = hljs.getLanguage(language);
  if (!known || known.name === "Plain text") return null;
  return hljs.highlight(text, { language, ignoreIllegals: true }).value;
}
