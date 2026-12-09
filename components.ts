import { defineComponents } from "blume";

export default defineComponents({
  layout: {
    Logo: "./components/Logo.astro",
    Footer: "./components/Footer.astro",
  },
  mdx: {
    SpecStrip: "./components/SpecStrip.astro",
    DemoVideo: "./components/DemoVideo.astro",
    RunlitFigure: "./components/RunlitFigure.astro",
    VisualOverview: "./components/VisualOverview.astro",
    VisualPipelineChart: "./components/VisualPipelineChart.astro",
    BenchmarkDeck: "./components/BenchmarkDeck.astro",
    AgentSetupPrompt: "./components/AgentSetupPrompt.astro",
  },
});
