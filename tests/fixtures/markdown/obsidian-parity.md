---
title: Obsidian Parity Fixture
draft: false
tags:
  - markdown
  - acceptance
---

# 一级标题

## 二级标题

### 三级标题

#### 四级标题

##### 五级标题

###### 六级标题

Setext 标题
===

行内公式：$a^2 + b^2 = c^2$、分式 $\frac{a}{b}$ 与根式 $\sqrt{x}$。

段落：**粗体**、*斜体*、***粗斜体***、~~删除线~~、`行内代码`。[行内链接](https://example.com) 和 [引用链接][kite]。

硬换行第一行\
硬换行第二行

> 引用第一行
> 引用第二行
>
> > 嵌套引用

- 无序一
  - 嵌套无序
- 无序二

1. 第一项

2. 第二项

- [ ] 未完成任务
- [x] 已完成任务

---

| 列 A | 列 B |
| --- | --- |
| 内容 1 | 内容 2 |

| 左对齐 | 居中 | 右对齐 |
| :--- | :---: | ---: |
| L | C | R |

```rust
fn main() {
    let value = 1;

    println!("{value}");
}
```

~~~text
波浪线围栏代码块
~~~

```mermaid
flowchart LR
  Source[Markdown] --> Editor[Live editor]
  Editor --> Diagram[Mermaid SVG]
```

    fn indented() {
        println!("indented");
    }

<div>HTML block</div>

行内 HTML：<span>Kite Span</span> 与 <strong>强调</strong>。

脚注示例[^1]。

[^1]: 这里是脚注内容

[kite]: https://kite.dev

自动链接：https://example.com 与 <https://example.com>

转义：\*非斜体\* 与实体：&amp; &copy;

数学块：

$$
x^2 + y^2
$$

![Kite 图片](assets/kite.png)
