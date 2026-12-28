---
title: Customizing search results in PriEco
date: 2026-08-15
desc: Find out how you can customize PriEco results and Brave search and how it works.
image: /static/img/blog/goggles/hero.webp
---

## It was the most requested feature! And a pain to make it work {#feature}

Web search engines have too much power over what you see, read, interact with online.
The worst cases are personalized results, where they don't even show the other point of view on a problem.
Villainizing the other side and dividing people.

At PriEco we also must create a general algorithm designed to rank results as well as possible. But! Even though we strive to find the best information for your questions, it is impossible to please everyone.

The only solution is letting the community create filter lists you can apply and by giving you a really simple interface to adjust the ranking to your liking. Whether you use a filter or the base PriEco ranking.

## Side note {#side}

This is my first PriEco blog post and I don't have a history of writing articles.
If there is anything unclear, I should have digged deeper to, you have any other ideas, or you want to spread a positive message, please send it here.
I'll get a [Signal](https://signal.org/) message.

<div class="response">
    <form action="/submit_msg" method="POST">
    <input type="hidden" name="return_path" value="/blog/goggles">
        <textarea id="message" name="message" rows="8" placeholder="What's on your mind?" required></textarea>
        <button type="submit">Send</button>
    </form>
</div>

## What does it bring to you? {#bring}

Let's say you use Google or DuckDuckGo.
What are your options when you don't like some website?
You have there an option to block results from this domain but what if you don't want to full-on block it
but rather decrease the results to show them lower in results page and see less of them?
Or what if you like results from the domain and want to see them higher and more of them?

Or, or!
What if you'd like to apply whole filters and see only results from  trusted tech blogs,
small websites or there are many more of these filters and anyone can create them!

## How to use it? {#use}

Every time you make a search there is a "Quick Tune" (this is how it's called) icon at the right corner.
If you wish to personalize results, either boost, reduce or block results from a domain, you click it and adjust results page.

[![Search Quick Tune example](/static/img/blog/goggles/quick-tune.webp)](/search?t=all&q=Apple)

- ➖ icon means you don't want to tinker with the domain, and you want to fully let PriEco decide how it gets ranked. (It's the default behavior)
- 👍 icon means you like results from this domain, and you want to see them higher on the results page and more of them.
- 👎 icon means you don't like results from this domain and want to see them lower on the results page and less of them.
- 🚫 icon means you hate results from this domain and don't want to see them at all.

After you decide how you want the domains to perform, you need to perform the search again.

![Quick Tuned](/static/img/blog/goggles/quick-tuned.webp)

A new menu will appear in Quick Tune with all modified domains. So that you can modify the changes.

At the top right you have a download button. It exports your changes as a Goggle.

## Goggles: Sets of Rules! {#goggles}

As you've maybe noticed in Quick Tune, in the tutorial above, there is written "You have 0 active Goggles"
and as I just said, you've exported your Quick Tune modifications as a Goggle.

**So, what is it?**

A Goggle is a set of rules by which PriEco ranking has to behave.
It's what you've already done in Quick Tune but on a much larger scale.
Or well, we have created a Goggle together already, so at this scale too.
They work the same way as Quick Tune but are a bit more customizable and contain a bit more rules.

The main reason for Goggle's existence is their shareability.
PriEco has a whole [store](/goggles) of Goggles you can choose from, and this is where the link in Quick Tune leads.

## Standard {#standard}

There are a few other web search engines that support a similar feature.
I could have created my own too, and it would have been even easier to do.
But, I was aware that there is already a potential standard.
A filter potentially serving up to 100M monthly active users, with open source, sharable rules.
I decided to adopt its way of doing it.

Maybe you know that there exists a web search engine called Brave search.
Their Goggles are the ones I talked about.
I saw adopting them as a great thing to do as I'd help to standardize them and as we use the same syntax, they are fully cross compatible between us.
This allowed PriEco users to use Goggles created for Brave search.

## Improvements {#improvements}

I never want to just a copy-paste a feature or idea to PriEco without improving it and bringing own ideas to PriEco.
That's not to say Goggles were copy-pasted.
PriEco works differently than Brave search which meant that they had to be created from scratch.
I just followed their rules' syntax.
My main pain point with Brave search Goggles is that they have to created manually.
Which means manually writing down to a file hundreds, potentially thousands of rules.
This in my view dramatically slowed down their adoption as it's hard to create new ones.
Even though Brave Search is a popular search engine with billions of monthly queries, there is only a handful of Goggles made.

In PriEco you can just export your configuration as a Goggle and enable it even in Brave search!
This could allow creation of so many Goggles.

## API {#api}

PriEco has an API so that companies and users get access to PriEco results for their own products and tools.

Once a Goggle is in PriEco store, API customers can specify its ID in API requests, thus customizing their product experience too.
This results in higher usage of Goggles.

## Hosting {#hosting}

Brave search requires Goggles to be hosted on GitHub or GitLab.
As it's just a file online I wanted to allow hosting them anywhere.
You can use the mentioned platforms but even any other publicly accessible place on the internet.
It must open up in pure form without any styling tags, just the Goggle data itself.
Exactly what you get from PriEco export, for example.

## Final Words {#final}

Thank you dear reader for reading this blog post.
I hope you learned something new and enjoyed it.
I'd appreciate it if you gave [PriEco](https://prieco.net/) a try and told me how it went.
You could use the form in this post or join chat groups in footer.
