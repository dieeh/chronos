/** @type {import('tailwindcss').Config} */
export default {
  darkMode: "class",
  content: ["./index.html", "./src/**/*.{ts,tsx}"],
  theme: {
    extend: {
      fontFamily: {
        sans: [
          "-apple-system",
          "BlinkMacSystemFont",
          '"SF Pro Display"',
          '"SF Pro Text"',
          "Inter",
          '"Segoe UI"',
          "system-ui",
          "sans-serif",
        ],
      },
      transitionTimingFunction: {
        apple: "cubic-bezier(0.22, 1, 0.36, 1)",
      },
      keyframes: {
        "popover-in": {
          "0%": { opacity: "0", transform: "scale(0.96) translateY(-3px)" },
          "100%": { opacity: "1", transform: "scale(1) translateY(0)" },
        },
        "view-fade": {
          "0%": { opacity: "0", transform: "translateY(4px)" },
          "100%": { opacity: "1", transform: "translateY(0)" },
        },
        "view-forward": {
          "0%": { opacity: "0", transform: "translateX(12px)" },
          "100%": { opacity: "1", transform: "translateX(0)" },
        },
        "view-backward": {
          "0%": { opacity: "0", transform: "translateX(-12px)" },
          "100%": { opacity: "1", transform: "translateX(0)" },
        },
      },
      animation: {
        "popover-in": "popover-in 160ms cubic-bezier(0.22, 1, 0.36, 1) both",
        "view-fade": "view-fade 190ms cubic-bezier(0.22, 1, 0.36, 1) both",
        "view-forward":
          "view-forward 200ms cubic-bezier(0.22, 1, 0.36, 1) both",
        "view-backward":
          "view-backward 200ms cubic-bezier(0.22, 1, 0.36, 1) both",
      },
    },
  },
  plugins: [],
};
