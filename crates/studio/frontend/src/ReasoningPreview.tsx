import { Brain, ChevronRight } from 'lucide-react'

/** Public provider text is plain text, never parsed as Markdown or links. */
export function ReasoningPreview({ text, caption }: { text: string; caption: string }) {
  return (
    <details className="reasoning-preview">
      <summary>
        <Brain />
        推理摘要<small>{caption}</small>
        <ChevronRight />
      </summary>
      <p>{text}</p>
    </details>
  )
}
