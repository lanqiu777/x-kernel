import { useState, type RefObject } from 'react'
import { SlidersHorizontal, GitFork, BookOpen, Plus, Search, X, MessagesSquare } from 'lucide-react'
import { sessionTree, type SessionNode } from './cooperation'
import { groupDate, labels, matches, type Summary } from './domain'

export function Mark() {
  return (
    <svg viewBox="0 0 32 32" className="mark" aria-hidden="true">
      <path fill="currentColor" d="M0 4h10l9 12-9 12H0l9-12zM18 10l4-6h10l-9 12 9 12H22l-4-6 5-6z" />
    </svg>
  )
}

type Props = {
  items: Summary[]
  current: string
  choose: (id: string) => void
  manual: () => void
  settings: () => void
  online: boolean
  busy: boolean
  close: () => void
  input: RefObject<HTMLInputElement | null>
}
export function Sidebar({
  items,
  current,
  choose,
  manual,
  settings,
  online,
  busy,
  close,
  input,
}: Props) {
  const [search, setSearch] = useState('')
  const [tree, setTree] = useState(false)
  const rows = matches(items, search)
  function history(s: Summary) {
    return (
      <button
        className="history"
        disabled={busy}
        aria-current={current === s.id}
        title={s.title + ' · ' + labels[s.status]}
        onClick={() => choose(s.id)}
      >
        {s.branch && <GitFork aria-label="分支" />}
        <span>{s.title}</span>
        {!!s.pending && (
          <b className="unread" title="待确认消息">
            {s.pending}
          </b>
        )}
        <i className={'dot ' + s.status} aria-label={labels[s.status]} />
      </button>
    )
  }
  function branch({ row, children }: SessionNode) {
    return (
      <li key={row.id}>
        {history(row)}
        {children.length > 0 && <ol>{children.map(branch)}</ol>}
      </li>
    )
  }
  return (
    <aside className="sidebar" aria-label="会话导航">
      <div className="brand">
        <Mark />
        x-kernel <span>Studio</span>
        <button className="mobile icon" aria-label="关闭导航" onClick={close}>
          <X />
        </button>
      </div>
      <button
        className="new"
        disabled={busy}
        onClick={() => {
          setSearch('')
          choose('')
        }}
      >
        <Plus />
        新建会话<kbd>⇧ ⌘ O</kbd>
      </button>
      <label className="search">
        <Search />
        <input
          ref={input}
          value={search}
          placeholder="搜索会话"
          aria-label="搜索会话"
          onChange={(e) => setSearch(e.target.value)}
        />
        {search ? (
          <button className="icon" aria-label="清空搜索" onClick={() => setSearch('')}>
            <X />
          </button>
        ) : (
          <kbd>⌘ K</kbd>
        )}
      </label>
      <div className="picker">
        <button aria-pressed={!tree} onClick={() => setTree(false)}>
          最近会话
        </button>
        <button aria-pressed={tree} onClick={() => setTree(true)}>
          协作树
        </button>
      </div>
      <nav aria-label={tree ? '会话协作树' : '最近会话'}>
        {tree ? (
          <ol className="session-tree">{sessionTree(items, search).map(branch)}</ol>
        ) : (
          rows.map((s, i) => (
            <div key={s.id}>
              {(!i || groupDate(rows[i - 1].updated) !== groupDate(s.updated)) && (
                <h3>{groupDate(s.updated)}</h3>
              )}
              {history(s)}
            </div>
          ))
        )}
        {!rows.length && (
          <div className="empty">
            <MessagesSquare />
            {search ? '没有匹配的会话' : '暂无会话记录'}
          </div>
        )}
      </nav>
      <footer>
        <button onClick={settings}>
          <SlidersHorizontal />
          模型设置
        </button>
        <button onClick={manual}>
          <BookOpen />
          开发者 Wiki
        </button>
        <div>
          <i className={'dot ' + (online ? 'running' : 'failed')} />
          {online ? '本地服务已连接' : '本地服务未连接'}
        </div>
      </footer>
    </aside>
  )
}
