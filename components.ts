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
    AccuracyTable: "./components/AccuracyTable.astro",
    PayloadTable: "./components/PayloadTable.astro",
    AgentTable: "./components/AgentTable.astro",
    AgentRunTable: "./components/AgentRunTable.astro",
    MicroTable: "./components/MicroTable.astro",
    MicroMedian: "./components/MicroMedian.astro",
    CorpusTable: "./components/CorpusTable.astro",
    EnvironmentTable: "./components/EnvironmentTable.astro",
    AgentSetupPrompt: "./components/AgentSetupPrompt.astro",
  },
});
