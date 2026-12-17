export type Task<Ability> = (ability: Ability) => void | Promise<void>;
export type Question<Ability, Answer> = (ability: Ability) => Answer;

export function sequence<Ability>(...tasks: Task<Ability>[]): Task<Ability> {
  return async (ability) => {
    for (const task of tasks) await task(ability);
  };
}

export function actor<Ability>(ability: Ability) {
  return {
    attemptsTo(...tasks: Task<Ability>[]) {
      return sequence(...tasks)(ability);
    },
    asks<Answer>(question: Question<Ability, Answer>) {
      return question(ability);
    },
  };
}
