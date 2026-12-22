# Mermaid Diagram Fixture

## Flowchart

```mermaid
flowchart LR
  Open[Open document] --> Check{Has diagram?}
  Check -->|Yes| Render[Render Mermaid SVG]
  Check -->|No| Source[Show source]
  Render --> Ready[Ready]
  Source --> Ready
```

## Sequence

```mermaid
sequenceDiagram
  participant User
  participant Editor
  participant Renderer
  User->>Editor: Edit diagram
  Editor->>Renderer: Render Mermaid
  Renderer-->>Editor: SVG
  Editor-->>User: Live preview
```

## State

```mermaid
stateDiagram-v2
  [*] --> Editing
  Editing --> Rendering: Blur
  Rendering --> Ready: Render
  Rendering --> Error: Syntax error
  Error --> Editing: Fix
  Editing --> Rendering: Focus lost
  Ready --> [*]
```

## Class

```mermaid
classDiagram
  class Diagram {
    +String source
    +render() SVG
  }
  Diagram <|-- Flowchart
  Diagram <|-- Sequence
```

## Invalid Syntax Fallback

```mermaid
flowchart LR
  Broken -->
```
