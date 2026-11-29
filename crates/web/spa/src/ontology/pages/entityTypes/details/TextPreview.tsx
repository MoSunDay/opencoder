import { Segmented, Space, Typography } from "antd";
import { useState } from "react";
import ReactMarkdown from "react-markdown";
import { DEFAULT_THEME_MODE, PALETTES, SANS } from "../../../../theme.js";
import { useThemeMode } from "../../../../shell/themeMode.js";
import { MONO } from "../../../../ui/mono.js";

/// The preview iframe is a separate document: the --oc-* custom properties the
/// app stylesheet declares never cross that boundary, so the preview declares
/// the subset it paints with from the same `PALETTES[mode]` object theme.js
/// and styles/tokens.css share (never a second copy of the hex values). Each
/// entry becomes one `<name>:<value>;` declaration on the document's :root.
export const previewTokens = (mode: string): Record<string, string> => {
  const palette = PALETTES[mode] ?? PALETTES[DEFAULT_THEME_MODE];
  return {
    "--oc-bg-layout": palette.bgLayout,
    "--oc-fill-subtle": palette.fillSubtle,
    "--oc-border": palette.border,
    "--oc-border-strong": palette.borderStrong,
    "--oc-text": palette.text,
    "--oc-text-secondary": palette.textSecondary,
    "--oc-primary": palette.primary,
    "--oc-warning": palette.warning,
    "--oc-font-sans": SANS,
    "--oc-mono": MONO,
  };
};

const cssText = (text: string) => text.replace(/\s+/g, " ").trim();

/// Document CSS for the previewed HTML in one theme mode. Mirrors the Markdown
/// surfaces in app.css (body text on the canvas, code on the subtle fill
/// behind a hairline border, links in the reference blue) and pins
/// color-scheme so UA chrome (scrollbars, form controls, hr) follows the
/// active mode instead of painting a page of the other mode inside the
/// console. Content stays the only thing between <body> and </body>; rules
/// only style elements the content may contain.
const previewCss = (mode: string) => `:root{color-scheme:${mode};${Object.entries(previewTokens(mode)).map(([name, value]) => `${name}:${cssText(value)};`).join("")}}
body{font:14px/1.6 var(--oc-font-sans);color:var(--oc-text);background:var(--oc-bg-layout);margin:12px;overflow-wrap:anywhere}
a{color:var(--oc-primary)}
img{max-width:100%}
pre{white-space:pre-wrap;font-family:var(--oc-mono);background:var(--oc-fill-subtle);border:1px solid var(--oc-border);border-radius:6px;padding:8px 10px}
code{font-family:var(--oc-mono);background:var(--oc-fill-subtle);border-radius:4px;padding:0 4px}
pre code{background:none;padding:0}
mark{background:var(--oc-warning);color:var(--oc-bg-layout)}
blockquote{border-left:3px solid var(--oc-border-strong);color:var(--oc-text-secondary)}
table{max-width:100%;border-collapse:collapse}
th,td{border:1px solid var(--oc-border);padding:4px 8px}
th{background:var(--oc-fill-subtle)}
hr{border:0;border-top:1px solid var(--oc-border)}`;

function htmlDocument(content: string, themeMode: string): string {
  const policy = "default-src 'none'; style-src 'unsafe-inline'; img-src data:; base-uri 'none'; form-action 'none'";
  return `<!doctype html><html><head><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="${policy}"><style>${previewCss(themeMode)}</style></head><body>${content}</body></html>`;
}

export default function TextPreview({ name, content, format }: { name: string; content: string; format?: string }) {
  // The iframe cannot see <html data-theme>, so the active mode is read from
  // the context and baked into the srcDoc stylesheet.
  const themeMode = useThemeMode();
  const [mode, setMode] = useState<string | number>("preview");
  if (format !== "html") {
    const path = !content.includes("\n") && /^(?:\.?\.?\/|[\w.-]+\/)/.test(content) && !/^https?:\/\//i.test(content);
    return path ? <Typography.Paragraph copyable={{ text: content }} style={{ whiteSpace: "pre-wrap" }}>{content}</Typography.Paragraph>
      : <ReactMarkdown skipHtml components={{ a: ({ href, children }) => <a href={href} target="_blank" rel="noreferrer noopener">{children}</a> }}>{content}</ReactMarkdown>;
  }
  return <Space direction="vertical" style={{ width: "100%" }}>
    <Segmented aria-label={`${name}展示方式`} value={mode} onChange={setMode}
      options={[{ label: "预览", value: "preview" }, { label: "源码", value: "source" }]} />
    {mode === "preview" ? <iframe className="entity-html-preview" title={`${name}预览`} sandbox=""
      referrerPolicy="no-referrer" srcDoc={htmlDocument(content, themeMode)} />
      : <Typography.Paragraph copyable={{ text: content }}><pre>{content}</pre></Typography.Paragraph>}
  </Space>;
}
