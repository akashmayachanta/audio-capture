// A summary is an email in Markdown, then notes for the sender (what to check).
// `toHtml` covers what the prompt asks for, for the page and for pasting into a mail app.

const CHECKS = /^[\s#*>_]*check before sending[\s:*_]*/i

/** The email, and the notes under "Check before sending" (not part of the email). */
export function splitEmail(md: string): { email: string; checks: string } {
  const lines = md.replace(/\r\n/g, '\n').split('\n')
  // A heading, or the words alone at the start of a line: not a sentence that goes on.
  const at = lines.findIndex((l) => CHECKS.test(l) && (/^\s*(#|\*\*)/.test(l) || l.replace(CHECKS, '') === ''))
  if (at < 0) return { email: md.trim(), checks: '' }
  const email = lines.slice(0, at).join('\n').trim().replace(/\n\s*-{3,}$/, '').trim()
  const checks = [lines[at].replace(CHECKS, ''), ...lines.slice(at + 1)].join('\n').trim()
  return { email, checks }
}

const escape = (s: string) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;')

const CODE = /`([^`]+)`/g
const BOLD = /\*\*(.+?)\*\*/g
const ITALIC = /(^|[^*\w])\*([^*\s](?:[^*]*[^*\s])?)\*(?![*\w])/g
const RULE = /^\s*([-*_])(\s*\1){2,}\s*$/

/** Escapes first, so nothing the model wrote can become a tag. */
const inline = (s: string) =>
  escape(s.trim())
    .replace(CODE, '<code>$1</code>')
    .replace(BOLD, '<strong>$1</strong>')
    .replace(ITALIC, '$1<em>$2</em>')
    .replace(/&lt;br\s*\/?&gt;/gi, '<br>')

type Item = { indent: number; ordered: boolean; n: number; text: string }

function listHtml(items: Item[]): string {
  let out = ''
  let i = 0
  while (i < items.length) {
    const { indent, ordered, n } = items[i]
    out += ordered ? (n === 1 ? '<ol>' : `<ol start="${n}">`) : '<ul>'
    while (i < items.length && items[i].indent <= indent + 1 && items[i].ordered === ordered) {
      const { text } = items[i++]
      const nested: Item[] = []
      while (i < items.length && items[i].indent > indent + 1) nested.push(items[i++])
      out += `<li>${inline(text)}${listHtml(nested)}</li>`
    }
    out += ordered ? '</ol>' : '</ul>'
  }
  return out
}

const cells = (row: string) =>
  row
    .trim()
    .replace(/^\||\|$/g, '')
    .split('|')

// Inline, because mail apps drop style sheets.
const CELL = 'border:1px solid #999;padding:4px 8px;text-align:left;vertical-align:top'

function tableHtml(rows: string[]): string {
  const row = (r: string, tag: 'th' | 'td') => `<tr>${cells(r).map((c) => `<${tag} style="${CELL}">${inline(c)}</${tag}>`).join('')}</tr>`
  const [head, , ...body] = rows
  return `<table style="border-collapse:collapse"><thead>${row(head, 'th')}</thead><tbody>${body.map((r) => row(r, 'td')).join('')}</tbody></table>`
}

const LIST = /^(\s*)(?:([-*+])|(\d+)[.)])\s+(.*)$/
const TABLE_RULE = /^\s*\|?[\s:|-]*-[\s:|-]*\|[\s:|-]*$/

/** Without the quote marks or code fence some models put around the whole reply. */
const linesOf = (md: string) =>
  md
    .replace(/\r\n/g, '\n')
    .split('\n')
    .map((l) => l.replace(/^\s*> ?/, ''))
    .filter((l) => !l.startsWith('```'))

/** One HTML element per block. */
function blocks(md: string): string[] {
  const lines = linesOf(md)
  const out: string[] = []
  let para: string[] = []
  let items: Item[] = []
  const flush = () => {
    if (para.length) out.push(`<p>${para.map(inline).join('<br>')}</p>`)
    if (items.length) out.push(listHtml(items))
    para = []
    items = []
  }
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i]
    const item = line.match(LIST)
    const heading = line.match(/^#{1,6}\s+(.*)$/)
    if (!line.trim()) {
      // A blank line ends a paragraph, not a list: the next line decides that.
      if (para.length) flush()
    } else if (RULE.test(line)) {
      flush()
      out.push('<hr>')
    } else if (item) {
      if (para.length) flush()
      items.push({ indent: item[1].length, ordered: !item[2], n: Number(item[3] ?? 0), text: item[4] })
    } else if (items.length && /^\s/.test(line)) {
      items[items.length - 1].text += ` ${line.trim()}`
    } else if (heading) {
      flush()
      out.push(`<h3>${inline(heading[1])}</h3>`)
    } else if (line.includes('|') && TABLE_RULE.test(lines[i + 1] ?? '')) {
      flush()
      const from = i
      while (i + 1 < lines.length && lines[i + 1].includes('|')) i++
      out.push(tableHtml(lines.slice(from, i + 1)))
    } else {
      if (items.length) flush()
      para.push(line)
    }
  }
  flush()
  return out
}

/** For the page. */
export const toHtml = (md: string) => blocks(md).join('')

/**
 * For the clipboard. Teams shows paragraphs without a gap and Outlook with one, so all
 * margins go and an empty paragraph separates the blocks: the same look in both.
 */
export const toPasteHtml = (md: string) =>
  blocks(md)
    .map((b) =>
      b
        .replace(/^<(p|h3)>/, '<$1 style="margin:0">')
        .replace(/<(ol|ul)(?=[ >])/g, '<$1 style="margin-top:0;margin-bottom:0"')
        .replace(/<th( [^>]*)>(.*?)<\/th>/g, '<td$1><strong>$2</strong></td>')
        .replace(/<thead>|<\/thead><tbody>/g, (t) => (t === '<thead>' ? '<tbody>' : '')),
    )
    .join('<p style="margin:0">&nbsp;</p>')

/** For the clipboard's plain text (paste without formatting): the words without the Markdown marks. */
export const toText = (md: string) =>
  linesOf(md)
    .filter((l) => !RULE.test(l) && !TABLE_RULE.test(l))
    .map((l) => {
      const row = /^\s*\|.*\|\s*$/.test(l) ? cells(l).map((c) => c.trim()).join(' | ') : l.replace(/^#{1,6}\s+/, '')
      return row.replace(CODE, '$1').replace(BOLD, '$1').replace(ITALIC, '$1$2')
    })
    .join('\n')
    .replace(/\n{3,}/g, '\n\n')
    .trim()
