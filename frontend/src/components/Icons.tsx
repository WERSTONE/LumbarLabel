import type { ReactNode } from 'react';

export type IconName =
  | 'search'
  | 'x'
  | 'check'
  | 'chevronDown'
  | 'plus'
  | 'minus'
  | 'contrast'
  | 'eye'
  | 'eyeOff'
  | 'crosshair'
  | 'fit'
  | 'save'
  | 'template'
  | 'edit'
  | 'flip'
  | 'trash'
  | 'target'
  | 'help'
  | 'folder'
  | 'refresh'
  | 'alert'
  | 'rotate'
  | 'undo'
  | 'redo'
  | 'tag'
  | 'download'
  | 'polygon'
  | 'branch'
  | 'qc'
  | 'inbox'
  | 'layers'
  | 'lock'
  | 'sparkles'
  | 'settings'
  | 'stop'
  | 'archive'
  | 'chart'
  | 'history'
  | 'more'
  | 'send';

const PATHS: Record<IconName, ReactNode> = {
  search: (
    <>
      <circle cx="7" cy="7" r="4.2" />
      <path d="M10.2 10.2 13.5 13.5" />
    </>
  ),
  x: <path d="M4 4l8 8M12 4l-8 8" />,
  check: <path d="M3.2 8.4 6.5 11.5 12.8 4.8" />,
  chevronDown: <path d="M4 6.2 8 10.2l4-4" />,
  plus: <path d="M8 3.2v9.6M3.2 8h9.6" />,
  minus: <path d="M3.2 8h9.6" />,
  contrast: (
    <>
      <circle cx="8" cy="8" r="5.6" />
      <path d="M8 2.4a5.6 5.6 0 0 0 0 11.2z" fill="currentColor" stroke="none" />
    </>
  ),
  eye: (
    <>
      <path d="M1.6 8s2.4-4.4 6.4-4.4S14.4 8 14.4 8s-2.4 4.4-6.4 4.4S1.6 8 1.6 8Z" />
      <circle cx="8" cy="8" r="2" />
    </>
  ),
  eyeOff: (
    <>
      <path d="M2.4 2.4l11.2 11.2" />
      <path d="M5.2 4.3A7.7 7.7 0 0 1 8 3.6c4 0 6.4 4.4 6.4 4.4a12 12 0 0 1-2 2.6M10 11.5c-.6.2-1.3.5-2 .5-4 0-6.4-4.4-6.4-4.4a12 12 0 0 1 2-2.7" />
      <path d="M6.8 6.8a1.7 1.7 0 0 0 2.4 2.4" />
    </>
  ),
  crosshair: (
    <>
      <circle cx="8" cy="8" r="4" />
      <path d="M8 1.5v2.3M8 12.2v2.3M1.5 8h2.3M12.2 8h2.3" />
    </>
  ),
  fit: <path d="M2.5 6V3.5a1 1 0 0 1 1-1H6M10 2.5h2.5a1 1 0 0 1 1 1V6M13.5 10v2.5a1 1 0 0 1-1 1H10M6 13.5H3.5a1 1 0 0 1-1-1V10" />,
  save: (
    <>
      <path d="M3 2.5h8.2L13.5 4.8V13a.5.5 0 0 1-.5.5H3a.5.5 0 0 1-.5-.5V3a.5.5 0 0 1 .5-.5Z" />
      <path d="M5 2.5V6h5V2.5M5 13.5V9.5h6v4" />
    </>
  ),
  template: (
    <>
      <rect x="2.5" y="2.5" width="11" height="11" rx="2" />
      <path d="M8 5.2v5.6M5.2 8h5.6" />
    </>
  ),
  edit: (
    <>
      <path d="M3 13l.7-3.2L10.8 2.7a1 1 0 0 1 1.4 0l1.1 1.1a1 1 0 0 1 0 1.4L6.2 12.3 3 13Z" />
      <path d="M9.7 3.8l2.5 2.5" />
    </>
  ),
  flip: (
    <>
      <path d="M2.5 5.5h10.2M10 3l2.7 2.5L10 8" />
      <path d="M13.5 10.5H3.3M6 8l-2.7 2.5L6 13" />
    </>
  ),
  trash: (
    <>
      <path d="M3 4.5h10M6 4.5V3h4v1.5M4.2 4.5l.6 8.3a1 1 0 0 0 1 .9h4.4a1 1 0 0 0 1-.9l.6-8.3" />
      <path d="M6.7 7v4M9.3 7v4" />
    </>
  ),
  target: (
    <>
      <circle cx="8" cy="8" r="5.5" />
      <path d="M8 5v6M5 8h6" />
    </>
  ),
  help: (
    <>
      <circle cx="8" cy="8" r="5.8" />
      <path d="M6.3 6.2a1.8 1.8 0 1 1 2.8 1.5c-.7.5-1.1.9-1.1 1.8" />
      <circle cx="8" cy="11.7" r="0.7" fill="currentColor" stroke="none" />
    </>
  ),
  folder: <path d="M2 4.5a1 1 0 0 1 1-1h3l1.2 1.4H13a1 1 0 0 1 1 1v5.6a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1V4.5Z" />,
  refresh: (
    <>
      <path d="M13 8a5 5 0 1 1-1.5-3.6" />
      <path d="M13 2.8v2.9h-2.9" />
    </>
  ),
  alert: (
    <>
      <path d="M8 2.2 14 13H2L8 2.2Z" />
      <path d="M8 6.2v3.3" />
      <circle cx="8" cy="11.3" r="0.7" fill="currentColor" stroke="none" />
    </>
  ),
  undo: (
    <>
      <path d="M5.6 4.4 2.8 7.2l2.8 2.8" />
      <path d="M3.1 7.2h5.2a4.1 4.1 0 0 1 4.1 4.1v1.2" />
    </>
  ),
  redo: (
    <>
      <path d="M10.4 4.4 13.2 7.2l-2.8 2.8" />
      <path d="M12.9 7.2H7.7A4.1 4.1 0 0 0 3.6 11.3v1.2" />
    </>
  ),
  rotate: (
    <>
      <path d="M12.8 8a4.8 4.8 0 1 1-1.4-3.4" />
      <path d="M12.8 2.8v2.8H10" />
    </>
  ),
  tag: (
    <>
      <path d="M2.2 8.5 8.4 2.3h3.9a1.3 1.3 0 0 1 1.3 1.3v3.9l-6.2 6.2a1 1 0 0 1-1.4 0L2.2 9.9a1 1 0 0 1 0-1.4Z" />
      <circle cx="10.3" cy="5.7" r="1" fill="currentColor" stroke="none" />
    </>
  ),
  download: (
    <>
      <path d="M8 2.2v7.6M4.9 7l3.1 3.1 3.1-3.1" />
      <path d="M2.6 12.8h10.8" />
    </>
  ),
  polygon: (
    <>
      <path d="M8 2.4 13.2 6l-2 6.2H4.8l-2-6.2L8 2.4Z" />
      <circle cx="8" cy="2.4" r="1.1" fill="currentColor" stroke="none" />
      <circle cx="13.2" cy="6" r="1.1" fill="currentColor" stroke="none" />
      <circle cx="11.2" cy="12.2" r="1.1" fill="currentColor" stroke="none" />
      <circle cx="4.8" cy="12.2" r="1.1" fill="currentColor" stroke="none" />
      <circle cx="2.8" cy="6" r="1.1" fill="currentColor" stroke="none" />
    </>
  ),
  branch: (
    <>
      <circle cx="4" cy="3.2" r="1.4" />
      <circle cx="4" cy="12.8" r="1.4" />
      <circle cx="12" cy="5.2" r="1.4" />
      <path d="M4 4.6v6.8M12 6.6c0 2.6-2 3.7-4 3.7H4" />
    </>
  ),
  qc: (
    <>
      <path d="M8 1.9 13 3.4v4.3c0 3.1-2.1 5.2-5 6.4-2.9-1.2-5-3.3-5-6.4V3.4L8 1.9Z" />
      <path d="M5.9 8.1 7.3 9.5l2.9-3" />
    </>
  ),
  inbox: (
    <>
      <path d="M2.2 9.5 3.7 3.7a1 1 0 0 1 1-.7h6.6a1 1 0 0 1 1 .7l1.5 5.8v2.2a1 1 0 0 1-1 1H3.2a1 1 0 0 1-1-1V9.5Z" />
      <path d="M2.2 9.5h3.4l.7 1.4h3.4l.7-1.4h3.4" />
    </>
  ),
  layers: (
    <>
      <path d="M8 2.2 13.6 5.3 8 8.4 2.4 5.3 8 2.2Z" />
      <path d="m2.7 8 5.3 2.9L13.3 8M2.7 10.7 8 13.6l5.3-2.9" />
    </>
  ),
  lock: (
    <>
      <rect x="3.2" y="7" width="9.6" height="6.6" rx="1.6" />
      <path d="M5.4 7V5.4a2.6 2.6 0 0 1 5.2 0V7" />
      <circle cx="8" cy="10.2" r="1" fill="currentColor" stroke="none" />
    </>
  ),
  sparkles: (
    <>
      <path d="M6.4 2.2 7.5 5.3l3.1 1.1-3.1 1.1-1.1 3.1-1.1-3.1L2.2 6.4l3.1-1.1L6.4 2.2Z" />
      <path d="M11.8 8.7l.7 1.9 1.9.7-1.9.7-.7 1.9-.7-1.9-1.9-.7 1.9-.7.7-1.9Z" />
    </>
  ),
  settings: (
    <>
      <path d="M2.4 4.5h5.1M10 4.5h3.6M2.4 8h2.6M7.1 8h6.5M2.4 11.5h7.1M12.1 11.5h1.5" />
      <circle cx="9" cy="4.5" r="1.3" />
      <circle cx="6" cy="8" r="1.3" />
      <circle cx="11" cy="11.5" r="1.3" />
    </>
  ),
  stop: <rect x="4" y="4" width="8" height="8" rx="1.6" fill="currentColor" stroke="none" />,
  archive: (
    <>
      <path d="M2.2 5.2h11.6v7.6a1 1 0 0 1-1 1H3.2a1 1 0 0 1-1-1V5.2Z" />
      <path d="M1.8 2.2h12.4v3H1.8zM6.4 8h3.2" />
    </>
  ),
  chart: (
    <>
      <path d="M2.2 13.2h11.6M2.2 13.2V2.6" />
      <path d="M4.2 10.3 6.8 7.2l2.2 1.9 3.4-4.8" />
    </>
  ),
  history: (
    <>
      <path d="M3 8a5 5 0 1 0 1.5-3.6L3 6" />
      <path d="M3 3v3h3M8 4.9v3.2l2.2 1.3" />
    </>
  ),
  more: (
    <>
      <circle cx="3.4" cy="8" r="1.15" fill="currentColor" stroke="none" />
      <circle cx="8" cy="8" r="1.15" fill="currentColor" stroke="none" />
      <circle cx="12.6" cy="8" r="1.15" fill="currentColor" stroke="none" />
    </>
  ),
  send: (
    <>
      <path d="M8 13V3.4" />
      <path d="M4.1 7.3 8 3.4l3.9 3.9" />
    </>
  ),
};

export function Icon({
  name,
  size = 16,
  className,
  title,
}: {
  name: IconName;
  size?: number;
  className?: string;
  title?: string;
}) {
  return (
    <svg
      className={className}
      width={size}
      height={size}
      viewBox="0 0 16 16"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.5"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden={title ? undefined : true}
      role={title ? 'img' : undefined}
      focusable="false"
    >
      {title ? <title>{title}</title> : null}
      {PATHS[name]}
    </svg>
  );
}
