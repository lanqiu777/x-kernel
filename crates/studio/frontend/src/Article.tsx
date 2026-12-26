import { useState, useRef, useEffect, type ReactNode } from 'react'
import Markdown from 'react-markdown'
import gfm from 'remark-gfm'
import { Check, Copy, ExternalLink, X } from 'lucide-react'
import { useManual } from './api'
import { repository, wikiTarget } from './domain'

export function CopyButton({ read }: { read: () => string }) {
  const [state, set] = useState<'idle' | 'ok' | 'error'>('idle')
  useEffect(() => {
    if (state === 'idle') return
    const timer = setTimeout(() => set('idle'), 1800)
    return () => clearTimeout(timer)
  }, [state])
  async function copy() {
    try {
      await navigator.clipboard.writeText(read())
      set('ok')
    } catch {
      set('error')
    }
  }
  return (
    <button className="icon copy" onClick={copy} title="复制" aria-label="复制">
      {state === 'ok' ? <Check /> : state === 'error' ? '请手动复制' : <Copy />}
    </button>
  )
}

function CodeBlock({ children }: { children?: ReactNode }) {
  const pre = useRef<HTMLPreElement>(null)
  return (
    <div className="code">
      <pre ref={pre}>{children}</pre>
      <CopyButton read={() => pre.current?.textContent || ''} />
    </div>
  )
}

type Link = (href: string, children: ReactNode) => ReactNode
export function Article({ text, link }: { text: string; link?: Link }) {
  return (
    <div className="article">
      <Markdown
        skipHtml
        remarkPlugins={[gfm]}
        components={{
          pre: CodeBlock,
          table: ({ children }) => (
            <div className="table">
              <table>{children}</table>
            </div>
          ),
          img: ({ alt }) => <span>{alt}</span>,
          a: ({ href, children }) => {
            if (!href) return children
            if (link) return link(href, children)
            return /^https?:\/\//i.test(href) ? (
              <a href={href} rel="noopener noreferrer" target="_blank">
                {children}
              </a>
            ) : (
              children
            )
          },
        }}
      >
        {text}
      </Markdown>
    </div>
  )
}

export function Manual({ close }: { close: () => void }) {
  const { data = [], error } = useManual()
  const [current, set] = useState('Home')
  const page = data.find((p) => p.name === current)
  const link: Link = (href, children) => {
    const target = wikiTarget(href, data)
    if (target.page)
      return (
        <button className="link" onClick={() => set(target.page)}>
          {children}
        </button>
      )
    return (
      <a href={target.url} rel="noopener noreferrer" target="_blank">
        {children}
      </a>
    )
  }
  return (
    <section className="manual">
      <header className="between">
        <strong>开发者 Wiki</strong>
        <a
          href={repository + '/blob/main/docs/wiki/' + current + '.md'}
          target="_blank"
          rel="noreferrer"
        >
          在 GitHub 查看 <ExternalLink />
        </a>
        <button className="icon" aria-label="关闭文档" onClick={close}>
          <X />
        </button>
      </header>
      <div className="pages">
        <nav aria-label="Wiki 目录">
          {data.map((p, i) => (
            <button key={p.name} aria-current={p.name === current} onClick={() => set(p.name)}>
              <small>{String(i).padStart(2, '0')}</small>
              {i === 0 ? '首页' : p.body.split('\n', 1)[0].replace(/^# /, '')}
            </button>
          ))}
        </nav>
        <article key={current} tabIndex={0}>
          {page ? <Article text={page.body} link={link} /> : error?.message || '正在打开文档…'}
        </article>
      </div>
    </section>
  )
}
