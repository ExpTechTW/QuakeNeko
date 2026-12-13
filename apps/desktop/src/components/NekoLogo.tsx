import type { SVGProps } from "react"

/**
 * QuakeNeko brand mark: minimalist cat silhouette paired with a seismic
 * P/S pulse trace. Scales cleanly from 16 px in the top bar to 48 px+ in About.
 */
export function NekoLogo({ className, ...props }: SVGProps<SVGSVGElement>) {
  return (
    <svg
      viewBox="0 0 32 32"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      aria-hidden="true"
      className={className}
      {...props}
    >
      {/* Cat head with pointed ears */}
      <path
        d="M5.5 14.2V6.2C5.5 5.3 6.5 4.8 7.2 5.4L12.1 9.4C13.3 9.0 14.6 8.8 16 8.8C17.4 8.8 18.7 9.0 19.9 9.4L24.8 5.4C25.5 4.8 26.5 5.3 26.5 6.2V14.2C27.5 15.8 28 17.5 28 19.3C28 24.4 22.8 27.8 16 27.8C9.2 27.8 4 24.4 4 19.3C4 17.5 4.5 15.8 5.5 14.2Z"
        fill="currentColor"
        fillOpacity="0.12"
        stroke="currentColor"
        strokeWidth="1.75"
        strokeLinejoin="round"
      />
      {/* Inner ears */}
      <path
        d="M7.8 11.4V8.5L10.4 10.6"
        stroke="var(--accent)"
        strokeWidth="1.4"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
      <path
        d="M24.2 11.4V8.5L21.6 10.6"
        stroke="var(--accent)"
        strokeWidth="1.4"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
      {/* Eyes */}
      <circle cx="11.8" cy="15.8" r="1.45" fill="currentColor" />
      <circle cx="20.2" cy="15.8" r="1.45" fill="currentColor" />
      {/* Tiny nose */}
      <path
        d="M14.9 18.2H17.1L16 19.5Z"
        fill="var(--accent)"
      />
      {/* Seismic waveform pulse across the lower face */}
      <path
        d="M5.6 22.2H10.8L12.5 20.1L14.4 24.6L16.3 19.4L18.1 24.1L19.6 21.4L21.0 22.2H26.4"
        stroke="var(--accent)"
        strokeWidth="1.65"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  )
}
