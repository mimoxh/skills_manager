import { LoaderCircle } from "lucide-react";
import { Icon } from "./kit";

export function Loading({ text = "正在读取…" }: { text?: string }) {
  return <div className="sm-loading" role="status"><Icon className="sm-spin" icon={LoaderCircle} size={18} />{text}</div>;
}
