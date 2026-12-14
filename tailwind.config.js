const themedColor = (name) => ({ opacityValue }) => {
  if (opacityValue === undefined) {
    return `rgb(var(${name}))`;
  }
  return `rgb(var(${name}) / ${opacityValue})`;
};

/** @type {import('tailwindcss').Config} */
export default {
  content: ["./index.html", "./src/**/*.{js,ts,jsx,tsx}"],
  theme: {
    extend: {
      colors: {
        white: themedColor("--color-white"),
        // Logo blue — the circular arcs
        primary: {
          50: themedColor("--color-primary-50"),
          100: themedColor("--color-primary-100"),
          200: themedColor("--color-primary-200"),
          300: themedColor("--color-primary-300"),
          400: themedColor("--color-primary-400"),
          500: themedColor("--color-primary-500"),
          600: themedColor("--color-primary-600"),
          700: themedColor("--color-primary-700"),
          800: themedColor("--color-primary-800"),
          900: themedColor("--color-primary-900"),
          950: themedColor("--color-primary-950"),
        },
        // Logo gold — the heartbeat pulse
        accent: {
          50: themedColor("--color-accent-50"),
          100: themedColor("--color-accent-100"),
          200: themedColor("--color-accent-200"),
          300: themedColor("--color-accent-300"),
          400: themedColor("--color-accent-400"),
          500: themedColor("--color-accent-500"),
          600: themedColor("--color-accent-600"),
          700: themedColor("--color-accent-700"),
          800: themedColor("--color-accent-800"),
          900: themedColor("--color-accent-900"),
          950: themedColor("--color-accent-950"),
        },
        success: {
          200: themedColor("--color-success-200"),
          300: themedColor("--color-success-300"),
          400: themedColor("--color-success-400"),
          500: themedColor("--color-success-500"),
          600: themedColor("--color-success-600"),
        },
        danger: {
          200: themedColor("--color-danger-200"),
          300: themedColor("--color-danger-300"),
          400: themedColor("--color-danger-400"),
          500: themedColor("--color-danger-500"),
          600: themedColor("--color-danger-600"),
        },
        warning: {
          100: themedColor("--color-warning-100"),
          300: themedColor("--color-warning-300"),
          400: themedColor("--color-warning-400"),
          500: themedColor("--color-warning-500"),
          600: themedColor("--color-warning-600"),
        },
        // Premium dark themes (True dark & deep navy)
        surface: {
          50: themedColor("--color-surface-50"),
          100: themedColor("--color-surface-100"),
          200: themedColor("--color-surface-200"),
          300: themedColor("--color-surface-300"),
          400: themedColor("--color-surface-400"),
          500: themedColor("--color-surface-500"),
          600: themedColor("--color-surface-600"),
          700: themedColor("--color-surface-700"),
          800: themedColor("--color-surface-800"),
          850: themedColor("--color-surface-850"), // Rich panel
          900: themedColor("--color-surface-900"), // Deep panel
          950: themedColor("--color-surface-950"), // App background
        },
      },
      fontFamily: {
        sans: [
          "Inter",
          "system-ui",
          "-apple-system",
          "BlinkMacSystemFont",
          "Segoe UI",
          "Roboto",
          "sans-serif",
        ],
        mono: ["JetBrains Mono", "Fira Code", "monospace"],
      },
      animation: {
        "pulse-ring": "pulse-ring 2.5s cubic-bezier(0.215, 0.61, 0.355, 1) infinite",
        "slide-up": "slide-up 0.4s cubic-bezier(0.16, 1, 0.3, 1)",
        "slide-down": "slide-down 0.4s cubic-bezier(0.16, 1, 0.3, 1)",
        "fade-in": "fade-in 0.3s ease-out",
        "glow-pulse": "glow-pulse 3s ease-in-out infinite",
        "float": "float 6s ease-in-out infinite",
      },
      keyframes: {
        "pulse-ring": {
          "0%": { transform: "scale(0.8)", opacity: "0.8" },
          "100%": { transform: "scale(2.5)", opacity: "0" },
        },
        "slide-up": {
          "0%": { transform: "translateY(20px)", opacity: "0", scale: "0.95" },
          "100%": { transform: "translateY(0)", opacity: "1", scale: "1" },
        },
        "slide-down": {
          "0%": { transform: "translateY(-20px)", opacity: "0", scale: "0.95" },
          "100%": { transform: "translateY(0)", opacity: "1", scale: "1" },
        },
        "fade-in": {
          "0%": { opacity: "0" },
          "100%": { opacity: "1" },
        },
        "glow-pulse": {
          "0%, 100%": { opacity: "0.8", transform: "scale(1)" },
          "50%": { opacity: "0.4", transform: "scale(1.05)" },
        },
        "float": {
          "0%, 100%": { transform: "translateY(0px)" },
          "50%": { transform: "translateY(-10px)" },
        }
      },
    },
  },
  plugins: [],
};
