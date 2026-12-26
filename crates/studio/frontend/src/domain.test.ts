import { describe, expect, it } from 'vitest'
import { groupDate, matches, recipients, wikiTarget, type Detail } from './domain'

const detail: Detail = {
  id: 'demo',
  status: 'running',
  title: 'Rust 会话示例',
  updated: 0,
  tokens: 0,
  error: null,
  messages: [],
  agents: [
    { id: 1, parent: null, status: 'joining', paused: false, role: 'root', turns: 1 },
    { id: 2, parent: 1, status: 'ready', paused: true, role: 'reader', turns: 2 },
    { id: 3, parent: 1, status: 'done', paused: false, role: 'worker', turns: 2 },
  ],
}

describe('Studio', () => {
  it('filters mixed-language titles without changing the input', () => {
    expect(matches([detail], ' rust 会话 ')).toEqual([detail])
    expect(matches([detail], 'python')).toEqual([])
  })
  it('groups across a year boundary using local midnights', () => {
    const now = new Date(2027, 0, 1, 1)
    expect(groupDate(+now / 1000, now)).toBe('今天')
    expect(groupDate(+new Date(2026, 11, 31, 22) / 1000, now)).toBe('昨天')
    expect(groupDate(+new Date(2026, 11, 30, 23) / 1000, now)).toBe('更早')
  })
  it('keeps paused agents but removes terminal recipients', () => {
    expect(recipients(detail).map((a) => a.id)).toEqual([1, 2])
  })
  it.each(['offline', 'done', 'failed', 'cancelled'] as const)(
    'blocks live routing when %s',
    (status) => {
      expect(recipients({ ...detail, status })).toEqual([])
    },
  )
  it('keeps chapters inside Studio and resolves relative source links', () => {
    expect(wikiTarget('Kernel.md', [{ name: 'Kernel', body: '' }])).toEqual({ page: 'Kernel' })
    expect(wikiTarget('../../src/lib.rs', [])).toEqual({
      url: 'https://github.com/lanqiu777/x-kernel/blob/main/src/lib.rs',
    })
  })
})
