import { useEffect, useRef } from 'react'
import { Article, CopyButton } from './Article'
import { Mark } from './Sidebar'
import type { Detail } from './domain'

export function Conversation({ detail }: { detail: Detail }) {
  const feed = useRef<HTMLDivElement>(null)
  const pinned = useRef(true)
  useEffect(() => {
    const node = feed.current!
    if (pinned.current || detail.messages.at(-1)?.role === 'user') node.scrollTop = node.scrollHeight
  }, [detail.messages])
  return (
    <div
      className="feed"
      ref={feed}
      onScroll={({ currentTarget: node }) => {
        pinned.current = node.scrollHeight - node.scrollTop - node.clientHeight < 80
      }}
    >
      <div role="log" aria-label="消息" className="thread">
        {detail.messages.map(({ role, text }, index) => (
          <article key={index} className={role}>
            {role === 'user' ? (
              <p>{text}</p>
            ) : (
              <>
                <div className="author">
                  <Mark /> x-kernel
                </div>
                <Article text={text} />
                <CopyButton read={() => text} />
              </>
            )}
          </article>
        ))}
        {detail.status === 'running' && (
          <p className="working" role="status">
            <i />
            正在处理任务…
          </p>
        )}
        {detail.error && (
          <div className="warning" role="alert">
            {detail.error}
          </div>
        )}
      </div>
    </div>
  )
}
