# Your first local model

A local model runs on your own graphics card: it costs nothing per order, and your code stays on your computer. Whether it's any
good at coding depends on one thing, the **memory on the card**.

## Can your computer do it?

On Windows: Task Manager, Performance, GPU, "Dedicated GPU memory". The first number that counts is the one after the slash.

| Your card has | Start with | Download | How it did |
|---|---|---|---|
| less than 8 GB, or there's none | an API key | – | both big orders, for about a cent each |
| 8 to 20 GB | an API key, too | – | the models that fit aren't reliable enough yet (below) |
| 24 to 32 GB | `qwen3.8:27b` | 18 GB | both small orders, one of the two big ones |
| 48 GB or more | `qwen4:35b-a3b` | 37 GB | not tried in this comparison; over OpenRouter it did [many of ork's own orders](dogfood/v0.3.md) |

We tried it on 24 December 2026, with real work: tests for a file that had none (small), a form for a web page and a change in
five guides (big). `qwen3.5:9b`, for 8 GB, managed one of the two small ones and neither big one, and once said it had written a test that wasn't there.
`gpt-oss:20b`, for 16 GB, managed none. [All of it](dogfood/v1.0.md). It's a handful of orders, not a ranking, and new models come every month.

**With a key you lose nothing.** `ork init` sets it up in a minute, and a local model can join it later: run `ork init` again.

## Set it up

With [Ollama](https://ollama.com/download), on Windows. It installs without admin rights and runs in the background from then on.

1. **Install Ollama** from its page, and open it.
2. **Give the model room:** in Ollama's app, Settings, "Context length": **32k or more**. Don't skip this one. It's how much of a conversation the
   model gets to see. On a card under 24 GB [Ollama starts with 4k](https://docs.ollama.com/context-length), and a job of ork's needs 32k. More takes more
   of the card's memory.
3. **Download the model,** in a terminal: `ollama pull qwen3.8:27b`
4. **See whether it fits.** Ask it something, then look:

   ```
   ollama run qwen3.8:27b "Say hello"
   ollama ps
   ```

   `PROCESSOR` should say `100% GPU`, and `CONTEXT` 32768 or more. With `CPU` in it, the model doesn't fit on the card and will be very slow:
   close what else uses the card, or take the key.
5. **Tell ork,** in the repo you want to work on: `ork init`, then "Ollama, on this machine". It tries the model and says so when it
   has too little room.

On Linux without the app, set `OLLAMA_CONTEXT_LENGTH=32768` for Ollama's service and start it again. In LM Studio: `lms load MODEL --context-length 32768`.

## Is it fast enough?

`ork doctor` shows its speed, like `38 t/s` (tokens a second). The orders above took 4,000 to 34,000 tokens to write, and more to read. At 20 t/s,
10,000 tokens are 8 minutes, and an order gives up after 20.

## The first orders

- **Small ones.** One file, the functions by name, and a check that can fail. The README has [one to copy](../README.md#start-here).
- **Read the change, not the summary.** `ork diff` shows it. "Passed" means that your checks passed, no more.
- **You need the card for a game?** `ork drain ollama --now` takes ork's work off it, and `ork drain ollama --off` lets it back.
