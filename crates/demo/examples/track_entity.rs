use source2_demo::prelude::*;

#[derive(Default)]
struct Watch;
impl Observer for Watch {
    fn interests(&self) -> Interests {
        Interests::ENTITY_STATE | Interests::TICK_END
    }
    fn on_tick_end(&mut self, ctx: &Context) -> ObserverResult {
        if !(121430..=121580).contains(&ctx.tick()) {
            return Ok(());
        }
        for entity in ctx.entities().iter() {
            if entity.index() != 505 {
                continue;
            }
            let mut out = Vec::new();
            for field in entity.fields().iter() {
                if field.name.contains("Model")
                    || field.name.contains("model")
                    || field.name.contains("Effect")
                    || field.name.contains("Origin")
                    || field.name.contains("Render")
                {
                    out.push(format!("{}={:?}", field.name, field.value));
                }
            }
            println!(
                "TICK {} CLASS {} {}",
                ctx.tick(),
                entity.class().name(),
                out.join(" ")
            );
        }
        Ok(())
    }
}
fn main() {
    let path = std::env::args().nth(1).unwrap();
    let bytes = std::fs::read(path).unwrap();
    let mut parser = Parser::new(&bytes).unwrap();
    parser.add_observer(Watch::default());
    parser.run_to_tick(121580).unwrap();
}
