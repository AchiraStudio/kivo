// Renders AI replies. Builds React elements only (never raw HTML): replies can quote web pages,
// and anything injected into this window could call the app's backend.
import { Fragment, useState, type ReactNode } from 'react';
import { Check, Copy } from 'lucide-react';
import { openBrowserUrl } from '../../lib/api';

const INLINE = /(`[^`\n]+`)|(\*\*[^\n]+?\*\*)|(\*[^*\s][^*\n]*\*)|\[([^\]\n]+)\]\((https?:\/\/[^)\s]+)\)|(https?:\/\/[^\s<>()]+[^\s<>().,;:!?'"])/g;

function link(url: string, label: string, key: number) {
  return (
    <a
      key={key}
      href={url}
      title={url}
      onClick={(e) => {
        e.preventDefault();
        openBrowserUrl(url).catch(console.error);
      }}
      className="text-accent underline underline-offset-2 break-all"
    >
      {label}
    </a>
  );
}

function inline(text: string): ReactNode[] {
  const out: ReactNode[] = [];
  let last = 0;
  for (const m of text.matchAll(INLINE)) {
    const at = m.index ?? 0;
    if (at > last) out.push(text.slice(last, at));
    const [whole, code, bold, italic, label, url, bare] = m;
    if (code) {
      out.push(
        <code key={at} className="font-mono text-[0.92em] bg-muted border border-line rounded px-1 py-px">
          {code.slice(1, -1)}
        </code>,
      );
    } else if (bold) out.push(<strong key={at} className="font-bold text-heading">{inline(bold.slice(2, -2))}</strong>);
    else if (italic) out.push(<em key={at}>{inline(italic.slice(1, -1))}</em>);
    else if (url) out.push(link(url, label, at));
    else if (bare) out.push(link(bare, bare, at));
    last = at + whole.length;
  }
  if (last < text.length) out.push(text.slice(last));
  return out;
}

function CodeBlock({ code }: { code: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <div className="relative group">
      <pre className="bg-muted border border-line rounded-lg p-3 text-xs font-mono overflow-x-auto custom-scrollbar select-text">
        {code}
      </pre>
      <button
        type="button"
        aria-label="Salin kode"
        onClick={() => {
          navigator.clipboard.writeText(code);
          setCopied(true);
          setTimeout(() => setCopied(false), 1500);
        }}
        className="absolute top-2 right-2 p-1 rounded bg-card border border-line text-dim hover:text-heading opacity-0 group-hover:opacity-100 focus-visible:opacity-100 cursor-pointer"
      >
        {copied ? <Check size={12} /> : <Copy size={12} />}
      </button>
    </div>
  );
}

const cells = (line: string) => line.trim().replace(/^\||\|$/g, '').split('|').map((c) => c.trim());
const LIST_ITEM = /^(\s*)([-*•]|\d+\.)\s+(.*)$/;

export default function Markdown({ text }: { text: string }) {
  const lines = text.split('\n');
  const blocks: ReactNode[] = [];
  let i = 0;

  while (i < lines.length) {
    const line = lines[i];
    const key = i;
    if (!line.trim()) {
      i++;
    } else if (line.trim().startsWith('```')) {
      const code: string[] = [];
      for (i++; i < lines.length && !lines[i].trim().startsWith('```'); i++) code.push(lines[i]);
      i++;
      blocks.push(<CodeBlock key={key} code={code.join('\n')} />);
    } else if (line.trim().startsWith('|') && /^\s*\|[\s:|-]+\|?\s*$/.test(lines[i + 1] ?? '')) {
      const head = cells(line);
      const rows: string[][] = [];
      for (i += 2; i < lines.length && lines[i].trim().startsWith('|'); i++) rows.push(cells(lines[i]));
      blocks.push(
        <div key={key} className="overflow-x-auto custom-scrollbar border border-line rounded-lg">
          <table className="w-full text-xs text-left tnum">
            <thead className="bg-muted text-heading">
              <tr>{head.map((c, n) => <th key={n} className="px-2.5 py-1.5 font-semibold">{inline(c)}</th>)}</tr>
            </thead>
            <tbody>
              {rows.map((r, n) => (
                <tr key={n} className="border-t border-line">
                  {r.map((c, j) => <td key={j} className="px-2.5 py-1.5 align-top">{inline(c)}</td>)}
                </tr>
              ))}
            </tbody>
          </table>
        </div>,
      );
    } else if (/^#{1,6}\s/.test(line)) {
      blocks.push(<h3 key={key} className="font-bold text-heading pt-1">{inline(line.replace(/^#+\s/, ''))}</h3>);
      i++;
    } else if (LIST_ITEM.test(line)) {
      const items: RegExpMatchArray[] = [];
      for (; i < lines.length; i++) {
        const m = lines[i].match(LIST_ITEM);
        if (!m) break;
        items.push(m);
      }
      blocks.push(
        <ul key={key} className="space-y-1">
          {items.map((m, n) => (
            <li key={n} className="flex gap-2" style={{ marginLeft: Math.min(m[1].length, 8) * 6 }}>
              <span className="text-dim shrink-0 tnum">{/\d/.test(m[2]) ? m[2] : '•'}</span>
              <span className="min-w-0">{inline(m[3])}</span>
            </li>
          ))}
        </ul>,
      );
    } else {
      const para: string[] = [line];
      for (i++; i < lines.length && lines[i].trim() && !/^(\s*```|\s*\||#{1,6}\s)/.test(lines[i]) && !LIST_ITEM.test(lines[i]); i++) {
        para.push(lines[i]);
      }
      blocks.push(
        <p key={key}>
          {para.map((p, n) => (
            <Fragment key={n}>
              {n > 0 && <br />}
              {inline(p)}
            </Fragment>
          ))}
        </p>,
      );
    }
  }

  return <div className="space-y-2 leading-relaxed select-text break-words">{blocks}</div>;
}
