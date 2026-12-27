import { useState } from 'react'
import { GitFork, CornerLeftUp, X } from 'lucide-react'
import type { Detail, Summary } from './domain'

export function Branches({
  detail,
  items,
  choose,
  busy,
}: {
  detail: Detail
  items: Summary[]
  choose: (id: string) => void
  busy: boolean
}) {
  const children = items.filter((row) => row.branch?.parent === detail.id)
  const parent = items.find((row) => row.id === detail.branch?.parent)
  if (!detail.branch && !children.length) return null
  return (
    <nav className="relations" aria-label="相关分支">
      {detail.branch && (
        <button
          disabled={!parent || busy}
          title={parent?.title}
          onClick={() => parent && choose(parent.id)}
        >
          <CornerLeftUp /> {parent ? '返回原会话' : '原会话不可用'} · 回答 {detail.branch.answer}
        </button>
      )}
      {children.map((child) => (
        <button key={child.id} disabled={busy} onClick={() => choose(child.id)} title={child.title}>
          <GitFork /> <span>{child.title}</span>
        </button>
      ))}
    </nav>
  )
}

export function ForkForm({
  answer,
  close,
  submit,
  pending,
  error,
}: {
  answer: number
  close: () => void
  submit: (name: string) => void
  pending: boolean
  error?: string
}) {
  const [name, setName] = useState('分支 · 回答 ' + answer)
  return (
    <form
      className="branch-form"
      onSubmit={(e) => {
        e.preventDefault()
        if (name.trim() && !pending) submit(name.trim())
      }}
    >
      <header className="between">
        <strong>从回答 {answer} 创建分支</strong>
        <button className="icon" type="button" aria-label="关闭" onClick={close}>
          <X />
        </button>
      </header>
      <p>保留截至这条回答的消息、工具记录和剩余预算。分支里的追问不会改变原会话。</p>
      <label>
        分支名称
        <input
          autoFocus
          value={name}
          onFocus={(e) => e.target.select()}
          onChange={(e) => setName(e.target.value)}
          maxLength={80}
        />
      </label>
      {error && (
        <div role="alert" className="warning">
          {error}
        </div>
      )}
      <button className="primary" disabled={pending || !name.trim()}>
        <GitFork />
        创建分支
      </button>
    </form>
  )
}
