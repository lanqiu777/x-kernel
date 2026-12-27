import { describe, expect, it } from 'vitest'
import { eligibleLeads, sessionTree } from './cooperation'
import type { Summary } from './domain'
import { duplicate, normalize, protocols, template } from './providers'

function row(id: string, lead: string | null = null): Summary {
  return { id, lead, title: id, status: 'done', updated: 0 }
}
describe('session ownership', () => {
  const child = row('child', 'parent')
  const parent = row('parent', 'lead')
  const root = row('lead')
  const fork = { ...row('fork'), branch: { name: 'fork', parent: 'child', answer: 1 } }
  const rows = [child, fork, parent, root]
  it('excludes descendants independent of list order and fork history', () => {
    expect(eligibleLeads(rows, 'lead')).toEqual([fork])
    expect(eligibleLeads(rows, 'parent')).toEqual([fork, root])
    expect(eligibleLeads(rows, 'child')).toEqual([fork, parent, root])
  })
  it('keeps the full lead chain while searching', () => {
    expect(sessionTree(rows, 'CHILD')).toEqual([
      { row: root, children: [{ row: parent, children: [{ row: child, children: [] }] }] },
    ])
  })
  it('does not lose sessions when a parent is missing', () => {
    expect(sessionTree([child], '')).toEqual([{ row: child, children: [] }])
  })
})

describe('model presets', () => {
  it('never transfers deployment state to a copy', () => {
    const entry = {
      ...template('deepseek'),
      id: 'id',
      name: '深度思考',
      ready: true,
      requires_key: true,
    }
    const spec = duplicate(entry)
    expect(Object.keys(spec).sort()).toEqual(['model', 'name', 'options'])
    expect(spec.name).not.toEqual(entry.name)
  })
  it('limits protocols to supported vendor pairs, and leaves compatible URLs blank', () => {
    expect(protocols.google).toEqual(['gemini'])
    expect(protocols.anthropic).toEqual(['messages'])
    expect(protocols.openai).toEqual(['responses', 'chat'])
    expect(template('compatible').model.endpoint).toBe('')
    expect(template('google').model.endpoint).toContain('{model}:{method}')
    expect(template('openai', 'chat').model.endpoint).toMatch(/chat\/completions$/)
    expect(template('deepseek').model.developer).toBe(false)
  })
  it('normalizes custom reasoning names without mutating the draft', () => {
    const spec = template('compatible')
    spec.options.effort = ' special  '
    const normalized = normalize(spec)
    expect(normalized.model.reasoning).toEqual(['special'])
    expect(normalized.options.effort).toBe('special')
    expect(normalize(normalized)).toEqual(normalized)
    expect(spec.model.reasoning).toEqual([])
  })
})

it('keeps extensionless imports unambiguous on case-insensitive systems', () => {
  const files = Object.keys(import.meta.glob('./**/*.{ts,tsx}'))
  const stems = files.map((path) => path.replace(/\.tsx?$/, '').toLowerCase())
  expect(stems.length).toBeGreaterThan(1)
  expect(new Set(stems).size).toBe(stems.length)
})
