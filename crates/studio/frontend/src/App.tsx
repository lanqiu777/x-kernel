import { useEffect, useRef, useState } from 'react'
import { Wrench, Activity, Cpu, Users, Moon, Network, PanelLeft, Sun, ChevronRight } from 'lucide-react'
import { useCatalog, useStudio } from './api'
import { Manual } from './Article'
import { Bindings } from './Bindings'
import { Providers } from './ProviderSettings'
import { Cooperation } from './SessionCollaboration'
import { ReviewBar } from './ReviewBar'
import { ToolAccess } from './ToolAccess'
import { accessPlan, type ToolMode } from './toolModes'
import { Composer } from './Composer'
import { Conversation } from './Conversation'
import { labels, recipients, type Command } from './domain'
import { Inspector, Modal, type Panel } from './Inspector'
import { Sidebar } from './Sidebar'
import { Emblem, Starters } from './Welcome'

import { Branches, ForkForm } from './Branches'
import './branches.css'
const compact = matchMedia('(max-width: 800px)')
function initialTheme() {
  try {
    return localStorage.getItem('studio-theme') === 'dark'
  } catch {
    return false
  }
}
function lastSession() {
  try {
    return sessionStorage.getItem('studio-session') || ''
  } catch {
    return ''
  }
}

export function App() {
  const [dark, setDark] = useState(initialTheme)
  const [id, select] = useState(lastSession)
  const [nav, setNav] = useState(!compact.matches)
  const [narrow, setNarrow] = useState(compact.matches)
  const [panel, show] = useState<Panel | 'wiki' | 'providers' | 'cooperation' | null>(null)
  const [target, setTarget] = useState(1)
  const [drafts, setDrafts] = useState<Record<string, string>>({})
  const input = useRef<HTMLTextAreaElement>(null)
  const search = useRef<HTMLInputElement>(null)
  const [point, setPoint] = useState<number | null>(null)
  const [binding, bind] = useState({ provider: 'default', workspace: 'default' })
  const [mode, setMode] = useState<ToolMode>('auto')
  const catalog = useCatalog()
  const { list, detail, trace, tools, calls, fork, mutation } = useStudio(
    id,
    panel === 'trace',
    panel === 'tools' || panel === 'models',
    { ...binding, tool_mode: mode },
  )
  const current = detail.data
  const busy = mutation.isPending || fork.isPending
  const online = list.isSuccess
  const failure = mutation.error || list.error || detail.error
  const providers = catalog.data?.providers || []
  const setup = Boolean(list.data?.setup)
  const baseModel = list.data?.model || '本地服务'
  const selected = current?.provider ?? binding.provider
  const config = providers.find((p) => p.id === selected)
  const model = current?.model || config?.model.model || baseModel
  const needsConfig = selected === 'default' ? setup : !config?.ready
  const grants = !id && list.data?.tool_modes && !needsConfig ? list.data : null
  const conflict = grants ? accessPlan(grants, mode, config).conflict : ''
  const active = current && ['running', 'paused', 'waiting', 'ready', 'joining'].includes(current.status)
  const settings = () => {
    if (narrow) setNav(false)
    show('providers')
  }
  const available = recipients(current)
  const recipient = available.find((a) => a.id === target)?.id ?? available[0]?.id ?? 1
  const draftKey = id + '/' + recipient
  const edit = (s: string) => setDrafts((old) => ({ ...old, [draftKey]: s }))
  const close = () => show(null)

  function choose(next: string) {
    if (busy) return
    mutation.reset()
    setTarget(1)
    select(next)
    if (narrow) setNav(false)
    if (!next) requestAnimationFrame(() => input.current?.focus())
  }
  function run(command: Command) {
    if (busy) return
    mutation.mutate(command, {
      onSuccess: (result) => {
        if (command.action === 'send') edit('')
        if (!id) select(result.id)
      },
    })
  }

  useEffect(() => {
    document.documentElement.dataset.theme = dark ? 'dark' : 'light'
    try {
      localStorage.setItem('studio-theme', document.documentElement.dataset.theme)
    } catch {
      /* private window */
    }
  }, [dark])
  useEffect(() => {
    try {
      sessionStorage.setItem('studio-session', id)
    } catch {
      /* private window */
    }
  }, [id])
  useEffect(() => {
    const resize = () => {
      setNarrow(compact.matches)
      setNav(!compact.matches)
    }
    compact.addEventListener('change', resize)
    return () => compact.removeEventListener('change', resize)
  }, [])
  useEffect(() => {
    function shortcut(e: KeyboardEvent) {
      if (!(e.metaKey || e.ctrlKey) || panel || point || e.isComposing) return
      if (e.key.toLowerCase() === 'k') {
        e.preventDefault()
        setNav(true)
        requestAnimationFrame(() => search.current?.focus())
      }
      if (e.key.toLowerCase() === 'o' && e.shiftKey) {
        e.preventDefault()
        choose('')
      }
    }
    window.addEventListener('keydown', shortcut)
    return () => window.removeEventListener('keydown', shortcut)
  })

  const sidebar = (
    <Sidebar
      items={(list.data?.sessions || []).map((row) => (current?.id === row.id ? current : row))}
      current={id}
      input={search}
      choose={choose}
      busy={busy}
      online={online}
      close={() => setNav(false)}
      settings={settings}
      manual={() => {
        if (narrow) setNav(false)
        show('wiki')
      }}
    />
  )
  const composer = (
    <Composer
      input={input}
      detail={current}
      text={drafts[draftKey] || ''}
      edit={edit}
      disabled={!online || busy || detail.isError || (!active && needsConfig) || !!conflict}
      grants={
        grants && (
          <ToolAccess disabled={busy} setup={grants} mode={mode} change={setMode} config={config} />
        )
      }
      binding={
        <Bindings
          value={binding}
          change={bind}
          model={baseModel}
          setup={setup}
          disabled={busy}
          settings={settings}
          providers={providers}
          workspaces={list.data?.workspaces || ['default']}
        />
      }
      pending={busy}
      model={model}
      target={target}
      setTarget={setTarget}
      run={run}
      create={() => choose('')}
    />
  )
  return (
    <>
      {nav &&
        (narrow ? (
          <Modal name="会话导航" close={() => setNav(false)}>
            {sidebar}
          </Modal>
        ) : (
          sidebar
        ))}
      <main>
        <header className="top">
          <button
            className="icon"
            aria-label="切换导航"
            aria-expanded={nav}
            onClick={() => setNav(!nav)}
          >
            <PanelLeft />
          </button>
          <span className="crumb">
            {current?.workspace && current.workspace !== 'default' ? current.workspace : '工作区'}
          </span>
          <ChevronRight className="crumb" />
          <strong>{id ? current?.title || '读取会话' : '新会话'}</strong>
          {current && <span className="status">{labels[current.status]}</span>}
          <div className="grow" />
          {current && (
            <>
              <button aria-label="会话协作" title="会话协作" onClick={() => show('cooperation')}>
                <Users />
                <span>协作</span>
                {!!current.pending && <b className="unread">{current.pending}</b>}
              </button>
              <button aria-label="Agent 成员" onClick={() => show('agents')}>
                <Network /> <span>Agent {current.agents.length}</span>
              </button>
              <button aria-label="工具调用" onClick={() => show('tools')}>
                <Wrench />
                <span>工具</span>
              </button>
              <button aria-label="模型请求" title="模型请求" onClick={() => show('models')}>
                <Cpu />
                <span>模型</span>
              </button>
              <button aria-label="运行事件" onClick={() => show('trace')}>
                <Activity /> <span>事件</span>
              </button>
            </>
          )}
          <button
            className="icon"
            aria-label="切换主题"
            title={dark ? '浅色模式' : '深色模式'}
            onClick={() => setDark(!dark)}
          >
            {dark ? <Sun /> : <Moon />}
          </button>
        </header>
        {current?.tool_mode === 'review' && <ReviewBar key={id} id={id} active={!!active} />}
        {failure && (
          <div className="warning" role="alert">
            {failure instanceof TypeError
              ? '无法连接本地服务，请确认 Studio 正在运行。'
              : failure.message}
            <button
              onClick={() => {
                mutation.reset()
                void list.refetch()
                if (id) void detail.refetch()
              }}
            >
              刷新
            </button>
          </div>
        )}
        {current && needsConfig && (
          <div className="warning">
            当前模型配置不可用。<button onClick={settings}>检查配置</button>
          </div>
        )}
        {!id ? (
          <div className="landing">
            <section className="welcome">
              <Emblem />
              <h1>今天想完成什么？</h1>
              <p>
                {needsConfig ? (
                  <button className="configure" onClick={settings}>
                    {config ? '解锁模型配置' : '先配置模型，再开始会话'}
                  </button>
                ) : model === '团队演示' ? (
                  '本地模拟模型 · 发送任一任务，体验双成员发布演练。'
                ) : model === '本地演示' ? (
                  '当前为本地回显演示，退出后会清除会话。'
                ) : (
                  '描述你的任务，或从下方的示例开始。'
                )}
              </p>
              {composer}
              <Starters
                fill={(prompt) => {
                  if (!busy) {
                    edit(prompt)
                    input.current?.focus()
                  }
                }}
              />
            </section>
          </div>
        ) : current ? (
          <>
            <Branches detail={current} items={list.data?.sessions || []} choose={choose} busy={busy} />
            <Conversation
              key={id}
              calls={calls.data}
              detail={current}
              busy={busy}
              branch={(n) => {
                fork.reset()
                setPoint(n)
              }}
            />
            <div className="dock">{composer}</div>
          </>
        ) : (
          <div className="pending">{failure ? '请从侧栏选择其他会话或新建会话。' : '正在读取消息…'}</div>
        )}
      </main>
      {point !== null && (
        <Modal
          name="创建分支"
          close={() => {
            if (!busy) setPoint(null)
          }}
        >
          <ForkForm
            answer={point}
            pending={busy}
            error={fork.error?.message}
            close={() => {
              if (!busy) setPoint(null)
            }}
            submit={(name) =>
              fork.mutate(
                { name, answer: point },
                {
                  onSuccess: (result) => {
                    setPoint(null)
                    setTarget(1)
                    select(result.id)
                  },
                },
              )
            }
          />
        </Modal>
      )}
      {panel === 'providers' ? (
        <Modal name="模型设置" close={close}>
          <Providers
            initial={selected}
            close={close}
            select={(provider) => bind((old) => ({ ...old, provider }))}
          />
        </Modal>
      ) : panel === 'cooperation' ? (
        current && (
          <Modal name="会话协作" close={close}>
            <Cooperation
              current={current}
              items={list.data?.sessions || []}
              exchange={Boolean(list.data?.session_tools)}
              close={close}
              choose={(next) => {
                close()
                choose(next)
              }}
            />
          </Modal>
        )
      ) : panel === 'wiki' ? (
        <Modal name="开发者 Wiki" close={close}>
          <Manual close={close} />
        </Modal>
      ) : (
        panel &&
        current && (
          <Modal name="会话详情" close={close}>
            <Inspector
              panel={panel}
              change={show}
              detail={current}
              close={close}
              calls={calls.data}
              callsError={calls.error}
              tools={tools.data}
              toolsError={tools.error}
              events={trace.data}
              error={trace.error}
              target={(n) => {
                setTarget(n)
                close()
                input.current?.focus()
              }}
            />
          </Modal>
        )
      )}
    </>
  )
}
