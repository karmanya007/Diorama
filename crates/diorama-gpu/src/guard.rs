//! Every loop of a shader of Diorama's own format counts its steps, and all
//! loops of one invocation (one pixel or vertex) stop together after
//! [`STEPS`] of them. A wallpaper's own effect can then not keep the GPU busy
//! for ever: a loop that never ends would stall the whole desktop until the
//! driver resets the GPU, again with every frame.

use naga::{
    AddressSpace, BinaryOperator, Block, Expression, Function, GlobalVariable, Handle, Literal,
    Module, Scalar, Span, Statement, Type, TypeInner,
};

/// Loop steps one invocation may take, all loops together.
pub const STEPS: u32 = 16_384;

/// Adds the step count to every loop of `module`.
pub fn bound_loops(module: &mut Module) {
    let ty = module.types.insert(
        Type {
            name: None,
            inner: TypeInner::Scalar(Scalar::U32),
        },
        Span::UNDEFINED,
    );
    let zero = module
        .global_expressions
        .append(Expression::Literal(Literal::U32(0)), Span::UNDEFINED);
    let steps = module.global_variables.append(
        GlobalVariable {
            name: Some("diorama_steps".to_owned()),
            space: AddressSpace::Private,
            binding: None,
            ty,
            init: Some(zero),
            memory_decorations: Default::default(),
        },
        Span::UNDEFINED,
    );
    let functions = module.functions.iter_mut().map(|(_, f)| f);
    let entries = module.entry_points.iter_mut().map(|e| &mut e.function);
    for function in functions.chain(entries) {
        guard_function(function, steps);
    }
}

fn guard_function(function: &mut Function, steps: Handle<GlobalVariable>) {
    let mut body = std::mem::take(&mut function.body);
    let mut guard = None;
    guard_block(&mut body, function, steps, &mut guard);
    function.body = body;
}

/// Expressions every guard of a function shares (none need emitting).
#[derive(Clone, Copy)]
struct Shared {
    pointer: Handle<Expression>,
    one: Handle<Expression>,
    limit: Handle<Expression>,
}

fn guard_block(
    block: &mut Block,
    function: &mut Function,
    steps: Handle<GlobalVariable>,
    shared: &mut Option<Shared>,
) {
    for (statement, _) in block.span_iter_mut() {
        match statement {
            Statement::Block(inner) => guard_block(inner, function, steps, shared),
            Statement::If { accept, reject, .. } => {
                guard_block(accept, function, steps, shared);
                guard_block(reject, function, steps, shared);
            }
            Statement::Switch { cases, .. } => {
                for case in cases {
                    guard_block(&mut case.body, function, steps, shared);
                }
            }
            Statement::Loop {
                body, continuing, ..
            } => {
                guard_block(body, function, steps, shared);
                guard_block(continuing, function, steps, shared);
                let s = *shared.get_or_insert_with(|| {
                    let e = &mut function.expressions;
                    Shared {
                        pointer: e.append(Expression::GlobalVariable(steps), Span::UNDEFINED),
                        one: e.append(Expression::Literal(Literal::U32(1)), Span::UNDEFINED),
                        limit: e.append(Expression::Literal(Literal::U32(STEPS)), Span::UNDEFINED),
                    }
                });
                let old = std::mem::take(body);
                *body = guard(function, s);
                body.extend_block(old);
            }
            _ => {}
        }
    }
}

/// `steps += 1; if steps > STEPS { break; }`
fn guard(function: &mut Function, s: Shared) -> Block {
    let e = &mut function.expressions;
    let start = e.len();
    let now = e.append(Expression::Load { pointer: s.pointer }, Span::UNDEFINED);
    let next = e.append(
        Expression::Binary {
            op: BinaryOperator::Add,
            left: now,
            right: s.one,
        },
        Span::UNDEFINED,
    );
    let over = e.append(
        Expression::Binary {
            op: BinaryOperator::Greater,
            left: next,
            right: s.limit,
        },
        Span::UNDEFINED,
    );
    let mut block = Block::new();
    block.push(Statement::Emit(e.range_from(start)), Span::UNDEFINED);
    block.push(
        Statement::Store {
            pointer: s.pointer,
            value: next,
        },
        Span::UNDEFINED,
    );
    block.push(
        Statement::If {
            condition: over,
            accept: Block::from_vec(vec![Statement::Break]),
            reject: Block::new(),
        },
        Span::UNDEFINED,
    );
    block
}

#[cfg(test)]
mod tests {
    use super::*;

    fn validate(module: &Module) -> Result<(), String> {
        let mut v = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::default(),
        );
        v.validate(module).map(|_| ()).map_err(|e| format!("{e:?}"))
    }

    const LOOPS: &str = "
fn count(n: u32) -> u32 {
    var total = 0u;
    for (var i = 0u; i < n; i++) {
        var j = 0u;
        loop {
            if j > 3u { break; }
            j++;
            total += 1u;
            continuing { break if total > 1000000u; }
        }
    }
    while true { total += 1u; }
    return total;
}

@fragment
fn fs(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    switch u32(p.x) % 2u {
        case 0u: { loop { } }
        default: { }
    }
    return vec4(f32(count(10u)));
}
";

    #[test]
    fn every_loop_gets_its_step_and_the_module_stays_valid() {
        let mut module = naga::front::wgsl::parse_str(LOOPS).unwrap();
        validate(&module).unwrap();
        bound_loops(&mut module);
        validate(&module).unwrap();
        let mut guards = 0;
        let count = |block: &Block, guards: &mut usize| {
            fn walk(block: &Block, guards: &mut usize) {
                for s in block.iter() {
                    match s {
                        Statement::Loop {
                            body, continuing, ..
                        } => {
                            let guarded = matches!(body.get(1), Some(Statement::Store { .. }))
                                && matches!(body.get(2), Some(Statement::If { .. }));
                            *guards += usize::from(guarded);
                            walk(body, guards);
                            walk(continuing, guards);
                        }
                        Statement::Block(b) => walk(b, guards),
                        Statement::If { accept, reject, .. } => {
                            walk(accept, guards);
                            walk(reject, guards);
                        }
                        Statement::Switch { cases, .. } => {
                            for c in cases {
                                walk(&c.body, guards);
                            }
                        }
                        _ => {}
                    }
                }
            }
            walk(block, guards);
        };
        for (_, f) in module.functions.iter() {
            count(&f.body, &mut guards);
        }
        for e in &module.entry_points {
            count(&e.function.body, &mut guards);
        }
        assert_eq!(guards, 4, "for, loop, while and the empty loop");
        // One counter for the whole invocation.
        let counters = module
            .global_variables
            .iter()
            .filter(|(_, g)| g.name.as_deref() == Some("diorama_steps"))
            .count();
        assert_eq!(counters, 1);
    }

    #[test]
    fn shaders_without_loops_are_left_as_they_were() {
        let source = "@fragment fn fs() -> @location(0) vec4<f32> { return vec4(1.0); }";
        let mut module = naga::front::wgsl::parse_str(source).unwrap();
        let before = module.entry_points[0].function.body.len();
        bound_loops(&mut module);
        validate(&module).unwrap();
        assert_eq!(module.entry_points[0].function.body.len(), before);
    }
}
