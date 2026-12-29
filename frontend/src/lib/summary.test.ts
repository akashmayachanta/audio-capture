import { describe, expect, it } from 'vitest'
import { splitEmail, toHtml, toPasteHtml, toText } from './summary'

describe('splitEmail', () => {
  it('separates the notes for the sender from the email', () => {
    const md = '**Subject:** X\n\nHi all,\n\nThanks,\nAkash\n\n---\n\n## Check before sending\n\n- Owner of 5 is inferred\n'
    expect(splitEmail(md)).toEqual({ email: '**Subject:** X\n\nHi all,\n\nThanks,\nAkash', checks: '- Owner of 5 is inferred' })
  })
  it('accepts other ways to write the heading', () => {
    expect(splitEmail('Hi\n**Check before sending:** the name')).toEqual({ email: 'Hi', checks: 'the name' })
    expect(splitEmail('Hi\n### Check Before Sending\n1. a')).toEqual({ email: 'Hi', checks: '1. a' })
  })
  it('is all email without the heading', () => {
    expect(splitEmail('Hi all,\nplease check before sending it on.')).toEqual({ email: 'Hi all,\nplease check before sending it on.', checks: '' })
  })
})

describe('toPasteHtml', () => {
  it('spaces blocks with empty paragraphs: Teams shows no paragraph margins, Outlook does', () => {
    expect(toPasteHtml('Hi\n\nBye')).toBe('<p style="margin:0">Hi</p><p style="margin:0">&nbsp;</p><p style="margin:0">Bye</p>')
  })
  it('keeps the list indent and drops only its outer margins', () => {
    expect(toPasteHtml('3. a\n   - b')).toBe(
      '<ol style="margin-top:0;margin-bottom:0" start="3"><li>a<ul style="margin-top:0;margin-bottom:0"><li>b</li></ul></li></ol>',
    )
  })
  it('makes a plain table with a bold first row', () => {
    const html = toPasteHtml('| A | B |\n|---|---|\n| 1 | 2 |')
    expect(html).not.toMatch(/<t(h|head)\b/)
    expect(html).toMatch(/^<table [^>]*><tbody><tr><td [^>]*><strong>A<\/strong><\/td>/)
    expect(html).toMatch(/>2<\/td><\/tr><\/tbody><\/table>$/)
  })
})

describe('toText', () => {
  it('has no Markdown marks left', () => {
    expect(toText('**Subject:** X\n\n## Items\n\n1. **A:** `one`\n   - *b*\n\n| # | Action |\n|---|---|\n| 1 | Share **it** |\n\n---\n\nThanks,\nAkash')).toBe(
      'Subject: X\n\nItems\n\n1. A: one\n   - b\n\n# | Action\n1 | Share it\n\nThanks,\nAkash',
    )
  })
})

describe('toHtml', () => {
  it('escapes everything the model wrote', () => {
    expect(toHtml('<img src=x onerror=alert(1)> & **<b>**')).toBe('<p>&lt;img src=x onerror=alert(1)&gt; &amp; <strong>&lt;b&gt;</strong></p>')
  })
  it('keeps line breaks inside a paragraph', () => {
    expect(toHtml('Thanks,\nAkash')).toBe('<p>Thanks,<br>Akash</p>')
  })
  it('renders headings, rules and inline marks', () => {
    expect(toHtml('## Key *points*\n---\n`x`')).toBe('<h3>Key <em>points</em></h3><hr><p><code>x</code></p>')
    expect(toHtml('2 * 3 * 4')).toBe('<p>2 * 3 * 4</p>')
  })
  it('keeps one list across blank lines and wrapped lines', () => {
    expect(toHtml('1. **A:** one\n   more\n\n2. two\n\nEnd')).toBe('<ol><li><strong>A:</strong> one more</li><li>two</li></ol><p>End</p>')
  })
  it('nests lists by indent', () => {
    expect(toHtml('1. a\n   - b\n   - c\n2. d')).toBe('<ol><li>a<ul><li>b</li><li>c</li></ul></li><li>d</li></ol>')
  })
  it('goes on counting after an interruption', () => {
    expect(toHtml('3. c')).toBe('<ol start="3"><li>c</li></ol>')
  })
  it('renders a table with borders that survive pasting into an email', () => {
    const html = toHtml('| # | Action |\n|---|:---|\n| 1 | Share **it** |')
    expect(html).toMatch(/^<table style="border-collapse:collapse"><thead><tr><th style="border:1px solid [^"]+">#<\/th>/)
    expect(html).toContain('>Share <strong>it</strong></td></tr></tbody></table>')
  })
  it('unwraps a quoted or fenced reply', () => {
    expect(toHtml('> Hi\n>\n> Bye')).toBe('<p>Hi</p><p>Bye</p>')
    expect(toHtml('```markdown\nHi\n```')).toBe('<p>Hi</p>')
  })
})
