import { ArrowUpRight, Braces, ClipboardList, Workflow } from 'lucide-react'

const starters = [
  {
    icon: ClipboardList,
    name: '整理发布清单',
    prompt: '请整理一份版本发布清单，覆盖测试、上线验证与回滚。',
  },
  {
    icon: Workflow,
    name: '理解团队调度',
    prompt: '如何设计多 Agent 的消息队列，让运行中的成员可以接收新指令？',
  },
  {
    icon: Braces,
    name: '设计会话 API',
    prompt: '为一个多轮聊天应用设计 Rust 会话 API，区分恢复、追问和取消。',
  },
]

export function Emblem() {
  return (
    <svg className="emblem" viewBox="0 0 260 128" aria-hidden="true" fill="none">
      <defs>
        <linearGradient id="slab" x2="1" y2=".4">
          <stop stopColor="#bbafff" />
          <stop offset=".5" stopColor="#7852ed" />
          <stop offset="1" stopColor="#ac96ff" />
        </linearGradient>
        <linearGradient id="lid" x2=".9" y2="1">
          <stop stopColor="#fff" />
          <stop offset="1" stopColor="#d7ceff" />
        </linearGradient>
        <path id="plate" d="M84 37q-7 -4 0 -8l39 -20q7 -4 14 0l39 20q7 4 0 8l-39 20q-7 4 -14 0Z" />
        <path id="edge" d="M80.5 33v9q0 2 3.5 4l39 20q7 4 14 0l39-20q3.5-2 3.5-4v-9l-49.5 25Z" />
        <pattern id="dots" width="12" height="12" patternUnits="userSpaceOnUse">
          <circle cx="6" cy="6" r="1" fill="#a995f8" />
        </pattern>
      </defs>
      <rect x="8" y="17" width="244" height="93" rx="42" fill="url(#dots)" opacity=".32" />
      <g stroke="#9880ef" strokeWidth="1" strokeLinecap="round" opacity=".6">
        <path d="M32 68h32l21-11m-38-19 30 16m103 7 29-16h17m-47 42 30 15M58 94l18-10" />
        {[
          [32, 68],
          [47, 38],
          [226, 45],
          [209, 102],
          [58, 94],
        ].map(([cx, cy]) => (
          <circle key={cx} cx={cx} cy={cy} r="2.5" fill="#c4b7ff" />
        ))}
      </g>
      {[47, 24, 1].map((y, i) => (
        <g key={y} transform={'translate(0 ' + y + ')'}>
          <use href="#edge" fill="url(#slab)" />
          <use
            href="#plate"
            fill={i === 2 ? 'url(#lid)' : 'url(#slab)'}
            stroke="#f5f1ff"
            strokeWidth="1.4"
          />
        </g>
      ))}
      <path fill="#643ce5" d="M107 32l9-5 15 2 1-8 9-4-1 13 15 5-9 5-15-3-1 8-9 5 1-14z" />
    </svg>
  )
}

export function Starters({ fill }: { fill: (prompt: string) => void }) {
  return (
    <div className="starters">
      {starters.map(({ icon: Icon, name, prompt }) => (
        <button key={name} title={prompt} onClick={() => fill(prompt)}>
          <Icon />
          {name}
          <ArrowUpRight />
        </button>
      ))}
    </div>
  )
}
