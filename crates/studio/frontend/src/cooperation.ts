import { matches, type Summary } from './domain'

export type Mail = {
  id: string
  from: string
  to: string
  text: string
  created: number
  origin: 'user' | 'agent'
  status: 'pending' | 'delivered' | 'dismissed' | 'uncertain'
}

export const mailStatus = {
  pending: '待确认',
  delivered: '已投递',
  dismissed: '已忽略',
  uncertain: '投递结果未知',
} satisfies Record<Mail['status'], string>

// Branch lineage and team ownership are separate graphs. A fork can be led by
// any session except itself and its descendants in the ownership graph.
export function eligibleLeads(items: Summary[], id: string) {
  const excluded = new Set([id])
  const children = new Map<string, string[]>()
  for (const item of items) {
    if (!item.lead) continue
    const group = children.get(item.lead) ?? []
    group.push(item.id)
    children.set(item.lead, group)
  }
  for (const current of excluded) {
    for (const child of children.get(current) ?? []) excluded.add(child)
  }
  return items.filter((item) => !excluded.has(item.id))
}

export type SessionNode = { row: Summary; children: SessionNode[] }

export function sessionTree(items: Summary[], search: string) {
  const byId = new Map(items.map((item) => [item.id, item]))
  const selected = new Set<string>()
  for (const item of matches(items, search)) {
    let cursor: Summary | undefined = item
    while (cursor && !selected.has(cursor.id)) {
      selected.add(cursor.id)
      cursor = cursor.lead ? byId.get(cursor.lead) : undefined
    }
  }
  const nodes = new Map<string, SessionNode>()
  for (const row of items) {
    if (selected.has(row.id)) nodes.set(row.id, { row, children: [] })
  }
  const roots: SessionNode[] = []
  for (const node of nodes.values()) {
    const lead = node.row.lead && nodes.get(node.row.lead)
    if (lead) lead.children.push(node)
    else roots.push(node)
  }
  return roots
}

export function sessionLabel(item: Summary) {
  return item.title + ' · ' + item.id.slice(0, 6)
}
