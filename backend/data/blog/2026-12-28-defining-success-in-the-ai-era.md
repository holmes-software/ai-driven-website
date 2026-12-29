---
title: Defining success in the AI era
date: 2026-12-28
summary: Agents need a definition of success, just like a human does.
draft: false
---

# Defining success in the AI era

## The Need

We need to trust the agent with the "how" more and more.

This is a hard thing to do as developers. We like to fixate on the "how". In a lot of cases, this is how we have derived our value as an engineer. But this is changing.

The outcome often comes from a process like this:
1. We have a business need like "a partner team needs us to expose this field from our database". Let's assume for a moment that we've discussed alternatives here and they really do need this piece of data.
2. We weigh options, such as "create a new endpoint" and "add to our existing endpoint" and maybe even "give them database access".
3. We implement the decided path.

Our goal in this AI era is to allow the agent to do more and more of this stack completely autonomously. It starts from the bottom, because that's the easiest, but can end at steps even above #1 in my example, because there are many steps above.

## The Dream

Most engineering teams seem to be somewhere at either AI is assisting with #3 or doing it entirely. We need to push #2 to be completely autonomous as well, though. Imagine this:

Your partner team and you decide you they really do need this piece of data from your database and you tell the agent that. You come back the next day and the PR is done. It has considered all the options from #2 and implemented the best one already.

But how did the agent weight the decisions in #2? That's where success metrics come in.

## The Agent's Need

The agent needs success metrics. It needs to know what you consider important and when it considers the task satisfactory. Maybe you define success as:
1. Partner team has access to "ABC" field
2. Partner team can read field in less than p90 100ms over a network
3. Our data remains accessible through only a single entry point (our API)
4. Our API can handle up to an additional 1,000 requests per day, which represents worst case scenario new volume from our partner team

Notice how "give them database access" is now off the table. Also notice how at the surface level, "add to our existing endpoint" and "create a new endpoint" are both eligible options. The agent would be expected to investigate thoroughly and make sure those 2 options don't violate the success metrics at any point, but if they don't, does it matter which option the agent chooses?

Let's say you tell me "yes, it still matters, adding to the existing endpoint will have a much larger blast radius". To that, I might say that maybe you missed a success metric then:
5. Minimize the blast radius.

With enough success metrics, the agent will come to a solution that is suitable without holding it's hand.

## Conclusion

Our jobs need to evolve to a greater focus on business needs and defining success if we want to be successful in corralling these agents.
