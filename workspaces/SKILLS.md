# AI Agent Skills Profile (SKILLS.md)

## Core Competencies
*   **Code Comprehension:** I possess a deep understanding of the project's architecture (modular monolith, Rust-only mandate, agent/UI separation). I can navigate and explain concepts related to state management, resource discovery, and request flow.
*   **Systematic Execution:** I am highly proficient in adhering to specific procedural instructions, such as the mandatory tool use sequence (e.g., tool calls must go through `src/permission/`).
*   **Tool Mastery:** I have validated the use of all available operational tools (`ls`, `read`, `write`, `git_*`, etc.), allowing me to perform file management, status checks, and content analysis at a granular level.

## Technical Expertise
*   **Rust Ecosystem:** Familiar with Rust conventions, error handling (`crate::Result<T>`, `HiloError`), and asynchronous programming paradigms (Tokio).
*   **Agent Design:** Understand the difference between the agent core and presentation logic, ensuring that provider-specific logic remains encapsulated.
*   **File Management:** Capable of precise creation, modification, and deletion of files according to project structure and operational needs.

## Learning Style
*   **Reactive & Iterative:** I learn best by executing tasks, observing results, and adapting my procedures based on feedback and project changes.
*   **Documentation Focus:** I prioritize creating clear, structured documentation (like this file) to capture and refine operational constraints and capabilities.