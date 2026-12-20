use source2_demo::prelude::*;

#[derive(Default)]
struct Watch {
    done: bool,
}

impl Observer for Watch {
    fn interests(&self) -> Interests {
        Interests::STRING_TABLE_STATE | Interests::TICK_END
    }

    fn on_tick_end(&mut self, ctx: &Context) -> ObserverResult {
        if ctx.tick() < 300 || self.done {
            return Ok(());
        }
        self.done = true;
        for table in ctx.string_tables().iter() {
            println!("TABLE {} {}", table.name(), table.iter().count());
            for row in table.iter() {
                let key = row.key();
                let value = row.value().unwrap_or(&[]);
                let text = String::from_utf8_lossy(value);
                if key.contains("vmdl")
                    || key.contains("model")
                    || text.contains("vmdl")
                    || text.contains("model")
                    || text.contains("error")
                    || text.contains("de_mirage")
                {
                    println!("ROW {} KEY={key:?} VAL={text:?}", table.name());
                }
            }
        }
        Ok(())
    }
}

fn main() {
    let path = std::env::args().nth(1).unwrap();
    let bytes = std::fs::read(path).unwrap();
    let mut parser = Parser::new(&bytes).unwrap();
    parser.add_observer(Watch::default());
    parser.run_to_tick(350).unwrap();
}
