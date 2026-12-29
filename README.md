<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/banner-dark.png">
    <img src="docs/images/banner-light.png" alt="Overcoil. Your agent writes it once. Your Mac runs it, every time. Commands your coding agent writes, run by one local runtime on demand or on a schedule. High-risk ones wait for your Touch ID." width="100%">
  </picture>
</p>

<p align="center">
  <a href="LICENSE.md"><img src="https://img.shields.io/badge/license-Apache--2.0-2ea44f?style=flat" alt="License: Apache-2.0"></a>
  <a href="#install"><img src="https://img.shields.io/badge/macOS-15%2B%20on%20Apple%20silicon-0a84ff?style=flat&logo=apple&logoColor=white" alt="macOS 15 or later on Apple silicon"></a>
  <a href="spec/mcp/clients.md"><img src="https://img.shields.io/badge/works%20with-Claude%20Code%20%7C%20Codex-7c3aed?style=flat" alt="Works with Claude Code and Codex"></a>
  <a href="#features"><img src="https://img.shields.io/badge/runs%20from-Raycast%20%7C%20Stream%20Deck%20%7C%20CLI%20%7C%20MCP-e8590c?style=flat" alt="Runs from Raycast, Stream Deck, the command line and MCP"></a>
</p>

<p align="center">
  <a href="INSTALL.md"><img src="https://img.shields.io/badge/Install-0f766e?style=for-the-badge&logo=data:image/svg%2bxml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHdpZHRoPSIxNiIgaGVpZ2h0PSIxNiIgdmlld0JveD0iMCAwIDE2IDE2IiBmaWxsPSJub25lIj4KICA8cGF0aCBkPSJNMyAxMS41VjguNUMzIDguMjIzODYgMy4yMjM4NiA4IDMuNSA4QzMuNzc2MTQgOCA0IDguMjIzODYgNCA4LjVWMTEuNUM0IDExLjc3NjEgNC4yMjM4NiAxMiA0LjUgMTJIMTEuNUMxMS43NzYxIDEyIDEyIDExLjc3NjEgMTIgMTEuNVY4LjVDMTIgOC4yMjM4NiAxMi4yMjM5IDggMTIuNSA4QzEyLjc3NjEgOCAxMyA4LjIyMzg2IDEzIDguNVYxMS41QzEzIDEyLjMyODQgMTIuMzI4NCAxMyAxMS41IDEzSDQuNUMzLjY3MTU3IDEzIDMgMTIuMzI4NCAzIDExLjVaTTcuNSAzLjVDNy41IDMuMjIzODYgNy43MjM4NiAzIDggM0M4LjI3NjE0IDMgOC41IDMuMjIzODYgOC41IDMuNVY4LjI5Mjk3TDkuNjQ2NDggNy4xNDY0OEM5Ljg0MTc1IDYuOTUxMjIgMTAuMTU4MyA2Ljk1MTIyIDEwLjM1MzUgNy4xNDY0OEMxMC41NDg4IDcuMzQxNzUgMTAuNTQ4OCA3LjY1ODI1IDEwLjM1MzUgNy44NTM1Mkw4LjM1MzUyIDkuODUzNTJDOC4xNTgyNSAxMC4wNDg4IDcuODQxNzUgMTAuMDQ4OCA3LjY0NjQ4IDkuODUzNTJMNS42NDY0OCA3Ljg1MzUyQzUuNDUxMjIgNy42NTgyNSA1LjQ1MTIyIDcuMzQxNzUgNS42NDY0OCA3LjE0NjQ4QzUuODQxNzUgNi45NTEyMiA2LjE1ODI1IDYuOTUxMjIgNi4zNTM1MiA3LjE0NjQ4TDcuNSA4LjI5Mjk3VjMuNVoiIGZpbGw9IiNmZmZmZmYiLz4KPC9zdmc+Cg==" alt="Install"></a>
  <a href="ARCHITECTURE.md"><img src="https://img.shields.io/badge/Architecture-2563eb?style=for-the-badge&logo=data:image/svg%2bxml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHdpZHRoPSIxNiIgaGVpZ2h0PSIxNiIgdmlld0JveD0iMCAwIDE2IDE2IiBmaWxsPSJub25lIj4KICA8cGF0aCBkPSJNNyAxMS41VjguNUg2LjVDNS42NzE1NyA4LjUgNSA3LjgyODQzIDUgN1Y0SDMuNUMzLjIyMzg2IDQgMyAzLjc3NjE0IDMgMy41QzMgMy4yMjM4NiAzLjIyMzg2IDMgMy41IDNIMTIuNUMxMi43NzYxIDMgMTMgMy4yMjM4NiAxMyAzLjVDMTMgMy43NzYxNCAxMi43NzYxIDQgMTIuNSA0SDZWN0M2IDcuMjc2MTQgNi4yMjM4NiA3LjUgNi41IDcuNUgxMi41QzEyLjc3NjEgNy41IDEzIDcuNzIzODYgMTMgOEMxMyA4LjI3NjE0IDEyLjc3NjEgOC41IDEyLjUgOC41SDhWMTEuNUM4IDExLjc3NjEgOC4yMjM4NiAxMiA4LjUgMTJIMTIuNUMxMi43NzYxIDEyIDEzIDEyLjIyMzkgMTMgMTIuNUMxMyAxMi43NzYxIDEyLjc3NjEgMTMgMTIuNSAxM0g4LjVDNy42NzE1NyAxMyA3IDEyLjMyODQgNyAxMS41WiIgZmlsbD0iI2ZmZmZmZiIvPgo8L3N2Zz4K" alt="Architecture"></a>
  <a href="spec/README.md"><img src="https://img.shields.io/badge/Specifications-4f46e5?style=for-the-badge&logo=data:image/svg%2bxml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHdpZHRoPSIxNiIgaGVpZ2h0PSIxNiIgdmlld0JveD0iMCAwIDE2IDE2IiBmaWxsPSJub25lIj4KICA8cGF0aCBkPSJNMTEuNSAzLjVDMTEuNSAzLjIyMzg2IDExLjI3NjEgMyAxMSAzSDYuNDAwMzlDNS45NzIxIDMgNS42ODAxMiAzLjAwMDE3IDUuNDU1MDggMy4wMTg1NUM1LjIzNjE1IDMuMDM2NDcgNS4xMjQwNSAzLjA2OTU2IDUuMDQ1OSAzLjEwOTM4QzQuODU3OTMgMy4yMDUyMSA0LjcwNTIxIDMuMzU3OTMgNC42MDkzOCAzLjU0NTlDNC41Njk1NiAzLjYyNDA1IDQuNTM2NDcgMy43MzYxNSA0LjUxODU1IDMuOTU1MDhDNC41MDAxNyA0LjE4MDEyIDQuNSA0LjQ3MjEgNC41IDQuOTAwMzlWOS41MDI5M0M0LjkxODA5IDkuMTg4NDEgNS40MzY1MyA5IDYgOUgxMUMxMS4yNzYxIDkgMTEuNSA4Ljc3NjE0IDExLjUgOC41VjMuNVpNMTEgMTFDMTEuMjc2MSAxMSAxMS41IDExLjIyMzkgMTEuNSAxMS41QzExLjUgMTEuNzc2MSAxMS4yNzYxIDEyIDExIDEySDZDNS43MjM4NiAxMiA1LjUgMTEuNzc2MSA1LjUgMTEuNUM1LjUgMTEuMjIzOSA1LjcyMzg2IDExIDYgMTFIMTFaTTkuNSA0QzkuNzc2MTQgNCAxMCA0LjIyMzg2IDEwIDQuNUMxMCA0Ljc3NjE0IDkuNzc2MTQgNSA5LjUgNUg2LjVDNi4yMjM4NiA1IDYgNC43NzYxNCA2IDQuNUM2IDQuMjIzODYgNi4yMjM4NiA0IDYuNSA0SDkuNVpNMTIuNSA4LjVDMTIuNSA5LjMyODQzIDExLjgyODQgMTAgMTEgMTBINkM1LjE3MTU3IDEwIDQuNSAxMC42NzE2IDQuNSAxMS41QzQuNSAxMi4zMjg0IDUuMTcxNTcgMTMgNiAxM0gxMkMxMi4yNzYxIDEzIDEyLjUgMTMuMjIzOSAxMi41IDEzLjVDMTIuNSAxMy43NzYxIDEyLjI3NjEgMTQgMTIgMTRINkM0LjYxOTI5IDE0IDMuNSAxMi44ODA3IDMuNSAxMS41VjQuOTAwMzlDMy41IDQuNDg4NiAzLjQ5OTk4IDQuMTQ5MjQgMy41MjI0NiAzLjg3NDAyQzMuNTQ1NDMgMy41OTMwMSAzLjU5NDE0IDMuMzM0NDQgMy43MTc3NyAzLjA5MThDMy45MDk1MSAyLjcxNTU0IDQuMjE1NTQgMi40MDk1MSA0LjU5MTggMi4yMTc3N0M0LjgzNDQ0IDIuMDk0MTQgNS4wOTMwMSAyLjA0NTQzIDUuMzc0MDIgMi4wMjI0NkM1LjY0OTI0IDEuOTk5OTggNS45ODg2IDIgNi40MDAzOSAySDExQzExLjgyODQgMiAxMi41IDIuNjcxNTcgMTIuNSAzLjVWOC41WiIgZmlsbD0iI2ZmZmZmZiIvPgo8L3N2Zz4K" alt="Specifications"></a>
  <a href="CHANGELOG.md"><img src="https://img.shields.io/badge/Changelog-7c3aed?style=for-the-badge&logo=data:image/svg%2bxml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHdpZHRoPSIxNiIgaGVpZ2h0PSIxNiIgdmlld0JveD0iMCAwIDE2IDE2IiBmaWxsPSJub25lIj4KICA8cGF0aCBkPSJNMTMgOEMxMyA1LjIzODU4IDEwLjc2MTQgMyA4IDNDNS4yMzg1OCAzIDMgNS4yMzg1OCAzIDhDMyAxMC43NjE0IDUuMjM4NTggMTMgOCAxM0MxMC43NjE0IDEzIDEzIDEwLjc2MTQgMTMgOFpNMTQgOEMxNCAxMS4zMTM3IDExLjMxMzcgMTQgOCAxNEM0LjY4NjI5IDE0IDIgMTEuMzEzNyAyIDhDMiA0LjY4NjI5IDQuNjg2MjkgMiA4IDJDMTEuMzEzNyAyIDE0IDQuNjg2MjkgMTQgOFogTTcuNSA1QzcuNSA0LjcyMzg2IDcuNzIzODYgNC41IDggNC41QzguMjc2MTQgNC41IDguNSA0LjcyMzg2IDguNSA1VjcuNzkyOTdMOS44NTM1MiA5LjE0NjQ4QzEwLjA0ODggOS4zNDE3NSAxMC4wNDg4IDkuNjU4MjUgOS44NTM1MiA5Ljg1MzUyQzkuNjU4MjUgMTAuMDQ4OCA5LjM0MTc1IDEwLjA0ODggOS4xNDY0OCA5Ljg1MzUyTDcuNjQ2NDggOC4zNTM1MkM3LjU1MjcyIDguMjU5NzUgNy41IDguMTMyNjEgNy41IDhWNVoiIGZpbGw9IiNmZmZmZmYiLz4KPC9zdmc+Cg==" alt="Changelog"></a>
</p>
<p align="center">
  <a href="https://wonder.design"><img src="https://img.shields.io/badge/Designed%20in%20Wonder-1e1b4b?style=for-the-badge&logo=data:image/svg%2bxml;base64,PHN2ZyB3aWR0aD0iNjQwIiBoZWlnaHQ9IjY0MCIgdmlld0JveD0iMTkyIDE5MiA2NDAgNjQwIiBmaWxsPSJub25lIiB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHhtbG5zOnhsaW5rPSJodHRwOi8vd3d3LnczLm9yZy8xOTk5L3hsaW5rIj4KPHVzZSB4bGluazpocmVmPSIjc3Ryb2tlMF80Mjk0XzUxIiBmaWxsPSJ1cmwoI3BhaW50MF9saW5lYXJfNDI5NF81MSkiLz4KPHVzZSB4bGluazpocmVmPSIjc3Ryb2tlMF80Mjk0XzUxIiBmaWxsPSJ3aGl0ZSIgZmlsbC1vcGFjaXR5PSIwLjEiLz4KPGRlZnM+CjxsaW5lYXJHcmFkaWVudCBpZD0icGFpbnQwX2xpbmVhcl80Mjk0XzUxIiB4MT0iMTExMC42MiIgeTE9IjEyOS44MTkiIHgyPSI4NjkuNTI0IiB5Mj0iOTk4LjAwNyIgZ3JhZGllbnRVbml0cz0idXNlclNwYWNlT25Vc2UiPgo8c3RvcCBzdG9wLWNvbG9yPSIjRTlEQkQ1Ii8+CjxzdG9wIG9mZnNldD0iMC4xMjUiIHN0b3AtY29sb3I9IiNFRUQ0Q0IiLz4KPHN0b3Agb2Zmc2V0PSIwLjI1IiBzdG9wLWNvbG9yPSIjRUVEMkM4Ii8+CjxzdG9wIG9mZnNldD0iMC4zNzUiIHN0b3AtY29sb3I9IiNFRkNBQzgiLz4KPHN0b3Agb2Zmc2V0PSIwLjQ0MzcxIiBzdG9wLWNvbG9yPSIjRjNDMkNDIi8+CjxzdG9wIG9mZnNldD0iMC42MDA3ODMiIHN0b3AtY29sb3I9IiNGNEEwQ0MiLz4KPHN0b3Agb2Zmc2V0PSIwLjc1IiBzdG9wLWNvbG9yPSIjREI3REM3Ii8+CjxzdG9wIG9mZnNldD0iMC44NzUiIHN0b3AtY29sb3I9IiM4MThGRDciLz4KPHN0b3Agb2Zmc2V0PSIxIiBzdG9wLWNvbG9yPSIjNTY5NUQ5Ii8+CjwvbGluZWFyR3JhZGllbnQ+CjxwYXRoIGlkPSJzdHJva2UwXzQyOTRfNTEiIGQ9Ik03MDguMDU4IDIyMy4zMDJDNzQzLjk0NCAyMjAuNzM4IDc3Ny43OTYgMjM0LjQ3NyA3OTYuNjY2IDI2NS43MjlDODE4LjkwMiAzMDIuNTU3IDgwNC4xNzQgMzQ4LjcyNCA3ODguNjYgMzg4Ljg0OUw3NjcuNDQzIDQ0My43MjNDNzQ4LjczMyA1MDEuNTMyIDc0OC43MzMgNTYzLjc3MiA3NjcuNDQzIDYyMS41ODFMNzcxLjE1MSA2MzMuMDQ1Qzc4OS4wNjYgNjg4LjQgNzY4LjM5NyA3NDguOTQzIDcyMC4zNjkgNzgxLjc4NEM2ODMuNjMgODA2LjkwNiA2MzUuMzg4IDgwNy40NzIgNTk4LjA2OCA3ODMuMjIyQzU3Mi4xNDMgNzY2LjM3NSA1NDUuNTE3IDc0Ni43MDcgNTE0LjYyNyA3NDUuMzg1QzUxNC4wOTIgNzQ1LjM2MiA1MTMuNTU2IDc0NS4zNDYgNTEzLjAyIDc0NS4zMzZMNTExLjUgNzQ1LjMxNkM1MTAuNDY0IDc0NS4zMjIgNTA5LjQyNiA3NDUuMzUzIDUwOC4zOTEgNzQ1LjQwNkM0NzcuNTEzIDc0Ni45ODggNDUwLjg1NiA3NjYuMzc1IDQyNC45MzIgNzgzLjIyMkMzODcuNjEyIDgwNy40NzIgMzM5LjM2OSA4MDYuOTA2IDMwMi42MzEgNzgxLjc4NEMyNTQuNjAzIDc0OC45NDMgMjMzLjkzMiA2ODguMzk5IDI1MS44NDYgNjMzLjA0NUwyNTUuNTU3IDYyMS41ODFDMjc0LjI2NyA1NjMuNzcyIDI3NC4yNjcgNTAxLjUzMiAyNTUuNTU3IDQ0My43MjNMMjM0LjM0IDM4OC44NDlDMjE4LjgyNiAzNDguNzI0IDIwNC4wOTggMzAyLjU1NyAyMjYuMzM0IDI2NS43MjlDMjQ1LjIwNCAyMzQuNDc4IDI3OS4wNTMgMjIwLjczOSAzMTQuOTM5IDIyMy4zMDJDMzUxLjU3NyAyMjUuOTE5IDM4Mi44MjggMjU5Ljc4NyA0MDAuMDYgMjg2LjU4N0w0MDEuMTE0IDI4Ny45NzlDNDA4LjM5NCAyOTcuNTgyIDQyMi44ODkgMjk3LjQwNSA0MjkuOTMxIDI4Ny42MjZDNDQ3LjA2MyAyNjEuMTgzIDQ3Ny43MDcgMjQyLjMwMSA1MTEuNSAyNDIuMDM5TDUxMy4wODIgMjQyLjA2NEM1NDYuMjE4IDI0Mi44NTMgNTc2LjIwNSAyNjEuNTk3IDU5My4wNjkgMjg3LjYyNkM2MDAuMTExIDI5Ny40MDYgNjE0LjYwNiAyOTcuNTgzIDYyMS44ODYgMjg3Ljk3OUw2MjIuOTQgMjg2LjU4N0M2NDAuMTcyIDI1OS43ODcgNjcxLjQyMSAyMjUuOTE5IDcwOC4wNTggMjIzLjMwMlpNNDMxLjAwMyA0MDkuOTE5QzQwOC4yMTYgNDA5LjkxOSAzODkuNzQyIDQ0NC40MzkgMzg5Ljc0MiA0ODcuMDI0QzM4OS43NDIgNTI5LjYxIDQwOC4yMTYgNTY0LjEzMyA0MzEuMDAzIDU2NC4xMzNDNDUzLjc5MSA1NjQuMTMzIDQ3Mi4yNjUgNTI5LjYxIDQ3Mi4yNjUgNDg3LjAyNEM0NzIuMjY1IDQ0NC40MzkgNDUzLjc5MSA0MDkuOTE5IDQzMS4wMDMgNDA5LjkxOVpNNTkxLjk5MSA0MDkuOTE5QzU2OS4yMDQgNDA5LjkyIDU1MC43MzIgNDQ0LjQ0IDU1MC43MzIgNDg3LjAyNEM1NTAuNzMyIDUyOS42MDkgNTY5LjIwNCA1NjQuMTMyIDU5MS45OTEgNTY0LjEzM0M2MTQuNzc5IDU2NC4xMzMgNjMzLjI1MyA1MjkuNjEgNjMzLjI1MyA0ODcuMDI0QzYzMy4yNTMgNDQ0LjQzOSA2MTQuNzc5IDQwOS45MTkgNTkxLjk5MSA0MDkuOTE5WiIvPgo8L2RlZnM+Cjwvc3ZnPgo=" alt="Designed in Wonder"></a>
  <a href="https://x.com/NemanjaGemovic"><img src="https://img.shields.io/badge/Creator%20on%20X-000000?style=for-the-badge&logo=x&logoColor=white" alt="Creator on X: @NemanjaGemovic"></a>
  <a href="https://www.linkedin.com/in/nemanja-gemovic"><img src="https://img.shields.io/badge/Creator%20on%20LinkedIn-0a66c2?style=for-the-badge&logo=data:image/svg%2bxml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCAyNCAyNCI+PHBhdGggZmlsbD0iI2ZmZmZmZiIgZD0iTTIwLjQ1IDIwLjQ1aC0zLjU2di01LjU3YzAtMS4zMy0uMDItMy4wNC0xLjg1LTMuMDQtMS44NSAwLTIuMTQgMS40NS0yLjE0IDIuOTR2NS42N0g5LjM1VjloMy40MXYxLjU2aC4wNWMuNDgtLjkgMS42NC0xLjg1IDMuMzctMS44NSAzLjYgMCA0LjI3IDIuMzcgNC4yNyA1LjQ2djYuMjh6TTUuMzQgNy40M2EyLjA2IDIuMDYgMCAxIDEgMC00LjEzIDIuMDYgMi4wNiAwIDAgMSAwIDQuMTN6TTcuMTIgMjAuNDVIMy41NlY5aDMuNTZ2MTEuNDV6Ii8+PC9zdmc+" alt="Creator on LinkedIn"></a>
</p>

## Quick start

```sh
brew install --cask gemovicnemanja/tap/overcoil
```

1. **Open Overcoil** and follow setup. Choose the agents to connect, Claude Code or Codex, and one Touch ID at the end connects them.
2. **Ask your agent** to turn something you do by hand into an Overcoil command. It writes the command file and checks it against Overcoil.
3. **Run it** from Raycast, a Stream Deck key, `overcoil run`, your agent or a schedule. A low-risk command runs right away. A high-risk one waits in the menu bar for your Touch ID first.

It needs a Mac with Apple silicon and macOS 15 or later. [Install](#install) has the download and the rest.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/comparison-dark.png">
    <img src="docs/images/comparison-light.png" alt="How Overcoil compares. Open or source available: Overcoil (Apache-2.0) has all four; Autowright (MIT) and n8n (Sustainable Use) run the same steps every run and locally with no account, and partly approve versions. Closed source: Claude Code and ChatGPT scheduled tasks and Raycast Automations have none of the four. The four are same steps every run, High-risk versions approved, Touch ID for high-risk changes, and runs locally with no account. Footnotes: Autowright makes each approved edit a new version, and n8n's workflow reviews are an Enterprise preview. Overcoil asks for commands whose file marks them high risk, and low-risk ones run without asking. Overcoil's approval and Touch ID hold by default: the settings file can turn off Touch ID for approvals, and turning it off itself takes Touch ID." width="100%">
  </picture>
</p>

<p align="center"><sub>Compared from each product's own documentation on 23 December 2026: <a href="https://github.com/hansololz/autowright">Autowright</a>, <a href="https://docs.n8n.io/">n8n</a>, <a href="https://code.claude.com/docs/en/scheduled-tasks">Claude Code scheduled tasks</a>, <a href="https://learn.chatgpt.com/docs/automations?surface=app">ChatGPT scheduled tasks</a> and <a href="https://manual.raycast.com/ai/automations">Raycast Automations</a>.</sub></p>

Overcoil turns the things you repeat on your Mac into commands your agents write and your Mac runs. Claude Code or Codex writes each command as a plain Markdown file in your own folder, over MCP, and marks it low or high risk. A low-risk command runs without asking you. A high-risk one waits for one Touch ID, and any later change to what it runs asks again. Commands run on demand from Raycast, a Stream Deck key, the command line or your agent, or unattended on a schedule, and every run keeps its output and result.

## How it works

**Written by your agent, run by your Mac.**

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/how-it-works-dark.png">
    <img src="docs/images/how-it-works-light.png" alt="Written by your agent, run by your Mac. 1. Your agent writes it: Claude Code or Codex writes the procedure as a plain Markdown file in your folder, over MCP. 2. You approve what’s risky: low-risk commands run right away, a high-risk one waits for your Touch ID, and a change asks again. 3. Overcoil runs it, on demand or on a schedule, from Raycast, a Stream Deck key, the command line, your agent over MCP or a schedule, and every run keeps its output and result." width="100%">
  </picture>
</p>

1. **Your agent writes it.** Ask Claude Code or Codex to turn something you do by hand into a command. It writes a Markdown file with a short header and one Run block, marks it low or high risk, checks it against Overcoil, and can save example cases that show it works.
2. **You approve what’s risky.** Low-risk commands run right away, on a schedule or a button too. A high-risk one waits for you in the menu bar: you read what it runs and approve that exact version with Touch ID, and a change to what it runs asks again.
3. **Overcoil runs it.** One local runtime runs it on demand or on a schedule, keeps its output, result and artifacts, and tells you when something needs you. A failed run can go back to your agent with **Fix with**, and a fix to a high-risk command comes back to you for one Touch ID.

## Features

- **Commands are files you own.** Plain Markdown in folders you choose, readable without Overcoil and versioned with git if you like ([format](spec/format/README.md)).
- **You're asked only for high-risk work.** A command's file says `risk: low` or `risk: high`. Low-risk commands run without asking, when they are written and after every edit, even when they use a saved secret, a profile or a protected folder, or run on a schedule or a button. A high-risk command needs one Touch ID for each exact version, and one Touch ID on a high-risk flow also covers the low-risk commands and flows inside it. An agent you connect can start low-risk commands itself, unless you turn that off when you connect it.
- **The label decides, and Overcoil doesn't check it.** Whoever writes the file sets its risk, so a harmful command marked `low` runs without asking you. If other people or programs can write to your folder, or you want to read a command before it gets your secrets, turn on a stricter setting: `approval.needed_when.access` asks before low-risk commands use a secret, a profile or a protected folder, and `approval.needed_when.always` asks for every command ([approval settings](spec/policy/approval.md#the-approval-settings)).
- **Run it from where you work.** Raycast, a Stream Deck key, the `overcoil` command line, your agent over MCP, or a schedule. A result's Run again runs it once more.
- **Flows.** Chain commands into multi-step workflows with typed outputs, conditions, retries and clean-up steps ([flows](spec/format/flows.md)).
- **Secrets stay in your Keychain.** A command's file names the saved secrets it uses, and a run gets those and no others. A low-risk command gets them without asking you, unless a stricter setting says otherwise. Overcoil never puts a value in arguments, source or its own logs, and hides known values in a run's output, best effort: a command that transforms a secret before printing it can still show it.
- **One settings file.** Every default lives in `~/Overcoil/overcoil.yaml`, with a comment above each key saying what it does, its default and why. You or your agent edit it. Preferences apply when you save. A safety value that makes Overcoil stricter applies on save too, and one that loosens it, deletes kept data or cuts off access waits in the app for your Touch ID. Decisions you make in the app are written back to the file ([settings file](spec/storage/settings-file.md)).
- **Results you can read.** Every run keeps its output, a structured result and its artifacts, with the process outcome kept apart from the task outcome ([results](spec/results/README.md)).
- **No model inside.** Overcoil itself never calls an AI model. A command may call an agent CLI, like any other program.

## Commands

A command is one Markdown file: a short YAML header that says what it needs, and one Run block that says what it runs, or a flow block that runs other commands.

### Writing commands

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/commands-writing-dark.png">
    <img src="docs/images/commands-writing-light.png" alt="Claude Code calls Overcoil over MCP to read its guidance, validate the command, create it and save an example, then saves weekly-metrics-report.md: a header with low risk, a weekly schedule and a secret, and a Bash Run block. It ends: Saved to ~/Overcoil. It’s low risk, so it runs on Fridays without asking you." width="960">
  </picture>
</p>

Ask Claude Code or Codex for a command, and it reads Overcoil's guidance, checks the file against Overcoil and saves it in your folder. This is the example Overcoil offers for a first run:

````markdown
---
overcoil: 1
id: "8730cfc7-f70a-4e48-b37f-bff7d321c5e0"
name: print-message
title: Print a message
description: Prints the supplied message to captured output.
tags: [example]
risk: low
cwd:
  workspace: home
  path: "."
timeout_seconds: 10
params:
  - name: message
    type: text
    default: "Hello from Overcoil"
    max_length: 200
---

# Print a message

Prints the supplied text using the system printf program. It reads and changes nothing else and
uses no secret, so it is the command Overcoil offers to try a first run with and read its result.

## Run

```argv
["/usr/bin/printf", "%s\n", {"param": "message"}]
```
````

Your agent leaves the `id` out: Overcoil adds it when the file is created. Run blocks are `argv` lists or `bash` scripts run by a pinned, bundled GNU Bash, and a version 2 file may hold a `flow` block that runs other commands. The agent chooses `risk`: `high` for anything that deletes, publishes, deploys, sends or spends, and `low` for the rest. The [format specification](spec/format/README.md) covers parameters, schedules, profiles, secrets and flows.

### Versions and approval

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/commands-versions-dark.png">
    <img src="docs/images/commands-versions-light.png" alt="Every high-risk change waits for your Touch ID. A version history of Publish metrics report, three versions approved with Touch ID and version 4 waiting, beside the approval window showing what changed in version 4: three Run block lines and a new secret, as a diff, with Decline and Approve. Until you approve the new version, the command runs nothing, from any surface or schedule." width="960">
  </picture>
</p>

A high-risk command, such as one that publishes a report, runs only the version you approved. When a change touches what it runs, the app shows the change as a diff, and the command runs nothing, from any surface or schedule, until you approve the new version with Touch ID. A low-risk command runs its new version right away, also as a step of a high-risk flow you approved ([approval](spec/policy/approval.md)).

### Running commands

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/commands-running-dark.png">
    <img src="docs/images/commands-running-light.png" alt="Six cards: Raycast lists the command as a script command; Stream Deck keys show running, done and idle; the command line runs it with overcoil run; an agent asks over MCP; a schedule runs it weekly; one local runtime runs every one of them, and a high-risk version you haven’t approved runs from none of them." width="960">
  </picture>
</p>

Run a command from Raycast, a Stream Deck key, the `overcoil` command line, your agent over MCP or a schedule. Every one of them reaches the same local runtime, which runs the command's current version, or refuses it while a high-risk one waits for you, and keeps what it produced ([Raycast](spec/export/raycast.md), [Stream Deck](spec/export/stream-deck.md), [schedules](spec/scheduling/README.md)).

### Results

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/commands-results-dark.png">
    <img src="docs/images/commands-results-light.png" alt="Every run is kept, and a failure gets fixed. Notes that every run keeps its output, files and result, that the process outcome and the task outcome are kept apart, and that you can hand a failed run to your agent, where a fix to a high-risk command waits for your Touch ID. Beside them, the result window of a failed Weekly metrics report run with its output, Run again and Fix with Claude Code. It says: If its fix needs approval, it comes back to you for one Touch ID." width="960">
  </picture>
</p>

Every run keeps its output, a structured result and its artifacts. Whether the process exited and whether the task got done are separate facts. A failed run's **Fix with** hands its output and the command to your agent. The fix is a new version: a high-risk one waits for your Touch ID, and a low-risk one runs without asking ([results](spec/results/README.md), [Fix with](spec/policy/fix-handoff.md)).

## Install

Overcoil needs a Mac with Apple silicon and macOS 15 Sequoia or later. Install it with Homebrew:

```sh
brew install --cask gemovicnemanja/tap/overcoil
```

Or download `Overcoil-<version>.zip` from the [latest release](https://github.com/GemovicNemanja/overcoil/releases/latest) and unzip it. It is signed with Developer ID and notarized by Apple.

Then open Overcoil, and it walks you through setup. It keeps itself up to date. [INSTALL.md](INSTALL.md) has every step, where Overcoil keeps its files, updating, uninstalling and troubleshooting.

## Documentation

- [`ARCHITECTURE.md`](ARCHITECTURE.md): how Overcoil works and why, from the command file to the trust model.
- [`spec/`](spec/README.md): the contracts the code implements, with conformance fixtures.
- [`spec/decisions/`](spec/decisions/README.md): the decision record behind each seam.
- [`AGENTS.md`](AGENTS.md): the rules the work is done by, and the principles and standards the code is held to.

## FAQ

**Is Overcoil open source?** Yes. From version 0.10.2 it is licensed under the [Apache License 2.0](LICENSE.md): you may use, copy, modify and share it for any purpose, under the license's terms. Versions 0.10.1 and earlier were released under the Functional Source License (FSL-1.1-ALv2).

**Does Overcoil send my data anywhere?** No. The runtime, its store and your secrets stay on your Mac, and Overcoil calls no model or service of its own. What a command does is up to that command.

**Is approval a sandbox?** No. Approval decides what may run, and every command, approved or not, runs with your own permissions. Read what you approve.

**What stops a low-risk command from doing harm?** Nothing in Overcoil. `low` is what the command's author says, and Overcoil doesn't check it. Such a command can use any saved secret its file names, and with a protected folder in its file it gets the Full Disk Access you gave Overcoil. To be asked first, turn off "Run low-risk commands without asking" in setup, or set `approval.needed_when.access: true` in the settings file.

## Contributing

Bug reports, ideas and questions are welcome in [issues](https://github.com/GemovicNemanja/overcoil/issues) and [discussions](https://github.com/GemovicNemanja/overcoil/discussions). Pull requests are not accepted; [`CONTRIBUTING.md`](CONTRIBUTING.md) explains why, and how to build Overcoil from source if you want to. Report security problems privately, as [`SECURITY.md`](SECURITY.md) describes.

## Credits

Overcoil was designed in [Wonder](https://wonder.design), and its icons are [Wonder Icons](https://wonder.design/icons) ([source](https://github.com/aquila-lab/wonder-icons), MIT). Its type is [Inter](https://rsms.me/inter/). [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md) lists every work Overcoil carries and its license.

## License

Overcoil is © 2026 Nemanja Gemovic, licensed under the [Apache License, Version 2.0](LICENSE.md), with its notice in [`NOTICE`](NOTICE). Third-party components keep their own licenses, listed in [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md). The app carries all three in its `Contents/Resources` folder.

---

<p align="center">
  Made by Nemanja Gemovic · <a href="https://x.com/NemanjaGemovic">X @NemanjaGemovic</a> · <a href="https://github.com/GemovicNemanja">GitHub @GemovicNemanja</a>
</p>
