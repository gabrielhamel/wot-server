#![forbid(unsafe_code)]

//! A test actor owns the ability it uses to perform tasks and answer questions.
//! Tasks and questions are ordinary functions, including methods on the fixture.

#[derive(Debug)]
pub struct Actor<A = ()> {
    name: &'static str,
    ability: A,
}

impl Actor {
    pub fn named(name: &'static str) -> Self {
        Self { name, ability: () }
    }

    pub fn who_can<A>(self, ability: A) -> Actor<A> {
        Actor {
            name: self.name,
            ability,
        }
    }
}

impl<A> Actor<A> {
    pub fn name(&self) -> &'static str {
        self.name
    }

    pub fn into_ability(self) -> A {
        self.ability
    }

    pub fn ability(&self) -> &A {
        &self.ability
    }

    pub fn ability_mut(&mut self) -> &mut A {
        &mut self.ability
    }

    pub fn attempts_to<'a, R>(&'a mut self, task: impl FnOnce(&'a mut A) -> R) -> R {
        task(&mut self.ability)
    }

    /// Ask a single-input reader (for example a protocol decoder) about a payload.
    pub fn reads<I, R>(&self, input: I) -> R
    where
        A: Fn(I) -> R,
    {
        (self.ability)(input)
    }

    pub fn asks<'a, R>(&'a self, question: impl FnOnce(&'a A) -> R) -> R {
        question(&self.ability)
    }

    pub async fn attempts_to_async<'a, R>(
        &'a mut self,
        task: impl AsyncFnOnce(&'a mut A) -> R,
    ) -> R {
        task(&mut self.ability).await
    }

    pub async fn asks_async<'a, R>(&'a self, question: impl AsyncFnOnce(&'a A) -> R) -> R {
        question(&self.ability).await
    }
}
