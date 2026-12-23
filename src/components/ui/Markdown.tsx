import ReactMarkdown from "react-markdown";

/**
 * 显示 Skill 正文。默认不渲染 HTML；链接和图片只显示文字，不跳转也不联网。
 */
export function Markdown({ text }: { text: string }) {
  return (
    <div className="sm-md">
      <ReactMarkdown
        components={{
          a: ({ children, href }) => <span className="sm-md-link" title={href}>{children}</span>,
          img: ({ alt }) => <span className="sm-t3">［图片{alt ? `：${alt}` : ""}］</span>,
        }}
      >
        {text}
      </ReactMarkdown>
    </div>
  );
}

/** 把 SKILL.md 的元数据和正文分开；没有元数据时原样返回正文。 */
export function splitFrontmatter(text: string): { meta: string; body: string } {
  const match = text.replace(/^\uFEFF/, "").match(/^---\r?\n([\s\S]*?)\r?\n---[ \t]*(?:\r?\n|$)([\s\S]*)$/);
  return match ? { meta: match[1], body: match[2] } : { meta: "", body: text };
}
