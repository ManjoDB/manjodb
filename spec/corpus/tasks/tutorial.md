# MQL in ten minutes

MQL reads and changes a graph: **nodes** and the **edges** between them. Every node and edge has a type, an ID, and properties. An edge points from one node to another. A schema lists the types.

## Reading

```mql
find person: User
where person._id = $id
follow person through k: KNOWS to friend: User
show friend.name, k.since
take 20
```

- `find` starts from every node of one type and names it.
- `where` keeps the matches for which the condition is true.
- `follow` walks one edge from a node you have already named. `to` goes the way the edge points; `from` goes against it. It names the edge (optional) and the node at the other end. A node with three such edges gives three rows; a node with none gives no row.
- `show` lists the columns. `show distinct` removes repeated rows.
- `take` limits the rows of the whole result, not the edges of each node.

`$id` is a parameter, sent with the request. Strings are written in double quotes. IDs are strings.

## Conditions

`=`, `!=`, `<`, `<=`, `>`, `>=`, `x.p is present`, `x.p is missing`, `not`, `and`, `or`. Use parentheses whenever `and` and `or` are mixed.

A comparison with a missing property is neither true nor false. `where` drops it, and so does `where not (…)`. Use `is missing` to keep it.

## Writing

A `write` block runs its steps in order. If any step fails, nothing changes.

```mql
write
  add dana: User
  set dana.name = "Dana"
  node alice: User by _id = $alice_id
  require alice.age >= 18
  connect dana through k: KNOWS to alice
  show dana._id
end
```

| Step | Meaning |
| --- | --- |
| `add x: Type` | A new node |
| `node x: Type by _id = v` | An existing node. `by` also takes a unique property |
| `edge e: Type by _id = v` | An existing edge |
| `connect a through e: Type to b` | A new edge from `a` to `b` |
| `set x.p = v` | Changes a property |
| `clear x.p` | Removes a property |
| `require condition` | Fails the whole request unless the condition is true |
| `remove edge e` | Removes an edge |
| `remove node x` | Removes a node that has no edges |
| `remove node x with edges` | Removes a node and its edges |

Required properties and unique values are checked after the last step.
